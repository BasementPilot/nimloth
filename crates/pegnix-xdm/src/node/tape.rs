//! Going through a part of a document again that is read piece by piece.
//!
//! From a mark on, what is read is also remembered, so that the reader can go
//! back there. If that becomes too much, the source is asked for a
//! [checkpoint](NodeSource::checkpoint), and only what came before that is kept:
//! what follows is read again from where the source gets it. So the memory does
//! not depend on the size of the document, unless the source can only be read
//! once.

use super::stream::{NodeEvent, NodeSource, Resume};
use crate::error::{Error, Result};

/// How much is remembered by default, in bytes.
const REMEMBERED: usize = 8 << 20;

/// What was read since a mark.
struct Tape {
    events: Vec<NodeEvent>,
    /// The next event to repeat; after the last one, the source goes on.
    next: usize,
    size: usize,
    limit: usize,
    /// How many marks are on it.
    marks: usize,
    /// Where the source goes on after the events, if there are more than fit.
    then: Option<Box<dyn Resume>>,
    /// Whether the source has to go back to that place first.
    stale: bool,
}

impl Tape {
    fn ended(&self) -> bool {
        self.next >= self.events.len()
    }
}

/// A place to go back to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    tape: usize,
    event: usize,
}

/// A source with what was remembered of it.
pub(super) struct Tapes {
    source: Option<Box<dyn NodeSource>>,
    /// The source only goes on with the last one.
    tapes: Vec<Tape>,
    limit: usize,
    /// The steps of sources that were left.
    spent: u64,
    /// How often the source was read again.
    resumed: u64,
}

impl Tapes {
    pub fn new(source: Box<dyn NodeSource>) -> Self {
        Self { source: Some(source), tapes: Vec::new(), limit: REMEMBERED, spent: 0, resumed: 0 }
    }

    pub fn set_limit(&mut self, bytes: usize) {
        self.limit = bytes;
    }

    pub fn close(&mut self) {
        self.source = None;
        self.tapes.clear();
    }

    pub fn spent(&self) -> u64 {
        self.spent.saturating_add(self.source.as_ref().map_or(0, |s| s.spent()))
    }

    pub fn resumed(&self) -> u64 {
        self.resumed
    }

    /// Whether the source can be read again from any place.
    pub fn can_resume(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.can_resume())
    }

    pub fn next_event(&mut self) -> Result<Option<NodeEvent>> {
        while let Some(tape) = self.tapes.last_mut() {
            if let Some(event) = tape.events.get_mut(tape.next) {
                tape.next += 1;
                // Nobody goes back without a mark.
                let keep = tape.marks > 0;
                return Ok(Some(if keep { event.clone() } else { std::mem::replace(event, NodeEvent::End) }));
            }
            if tape.stale {
                if let Some(then) = &tape.then {
                    let source = then.resume()?;
                    self.spent = self.spent.saturating_add(self.source.as_ref().map_or(0, |s| s.spent()));
                    self.source = Some(source);
                    self.resumed += 1;
                }
                tape.stale = false;
            }
            if tape.marks > 0 {
                break;
            }
            self.tapes.pop();
        }
        let source = self.source.as_mut().ok_or_else(|| Error::unsupported("the streamed document was closed"))?;
        let event = source.next_event()?;
        if let (Some(event), Some(tape)) = (&event, self.tapes.last_mut().filter(|t| t.then.is_none())) {
            tape.size = tape.size.saturating_add(size(event));
            tape.events.push(event.clone());
            tape.next = tape.events.len();
            if tape.size > tape.limit {
                tape.then = source.checkpoint();
                if tape.then.is_none() {
                    tape.limit = usize::MAX;
                }
            }
        }
        Ok(event)
    }

    /// Marks the present place.
    pub fn mark(&mut self) -> Place {
        let known = self.tapes.last().is_some_and(|t| t.then.is_none() || !t.ended() || t.stale);
        if !known {
            let limit = self.limit.checked_shr(self.tapes.len() as u32).unwrap_or(0).max(self.limit.min(1 << 16));
            self.tapes.push(Tape { events: Vec::new(), next: 0, size: 0, limit, marks: 0, then: None, stale: false });
        }
        let tape = self.tapes.len().saturating_sub(1);
        let event = self.tapes.last_mut().map_or(0, |t| {
            t.marks += 1;
            t.next
        });
        Place { tape, event }
    }

    /// Goes back to a mark, which stays. Later marks are gone.
    pub fn rewind(&mut self, place: Place) {
        self.tapes.truncate(place.tape + 1);
        if let Some(tape) = self.tapes.last_mut() {
            tape.next = place.event;
            tape.stale = tape.then.is_some();
        }
    }

    /// Removes a mark.
    pub fn release(&mut self, place: Place) {
        if let Some(tape) = self.tapes.get_mut(place.tape) {
            tape.marks = tape.marks.saturating_sub(1);
        }
    }
}

/// About how much memory an event takes.
fn size(event: &NodeEvent) -> usize {
    size_of::<NodeEvent>()
        + match event {
            NodeEvent::End => 0,
            NodeEvent::Text(text) | NodeEvent::Comment(text) => text.len(),
            NodeEvent::ProcessingInstruction { target, data, .. } => target.len() + data.len(),
            NodeEvent::Start(start) => {
                let attributes = start.attributes.iter().map(|(_, value, _)| value.len() + 64).sum::<usize>();
                128 + attributes + start.namespaces.iter().map(|(_, uri)| uri.len() + 64).sum::<usize>()
            }
        }
}
