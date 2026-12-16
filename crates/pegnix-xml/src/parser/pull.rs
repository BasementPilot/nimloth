//! Parsing a document while it is read (ADR 0031). The text is parsed in
//! pieces that have whole tags, comments and so on; only text can be in several.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::Arc;

use pegnix_xdm::chars::is_xml_whitespace;
use pegnix_xdm::{
    Error, Location, NodeEvent, NodeSource, QName, Result, Resume, StartEvent, UnparsedEntity, WorkBudget,
};

use super::cursor::{Cursor, Origin};
use super::{Parser, State};
use crate::feed::Feed;
use crate::options::ParseOptions;
use crate::sink::{Attribute, Sink};

/// How many items are parsed at once.
const BATCH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Prolog,
    /// Before the document element.
    Start,
    Content,
    Epilog,
    Done,
}

/// Starts reading a document again, after so many bytes of it.
pub type Reopen = dyn Fn(u64) -> std::io::Result<Box<dyn Read + Send>> + Send + Sync;

/// Reads an XML document from its start to its end, for
/// [`StreamedDocument`](pegnix_xdm::StreamedDocument). The result is what
/// [`parse_document`](crate::parse_document) builds, but documents can be
/// larger than the memory: what was read is forgotten.
///
/// UTF-8, UTF-16 and encodings with one byte for each character are decoded
/// while they are read; a document in another one is read as a whole first.
pub struct DocumentReader {
    options: ParseOptions,
    budget: WorkBudget,
    feed: Feed,
    /// The text that is being parsed, and how far it was.
    window: String,
    position: usize,
    /// Where the window starts in the document.
    start: Location,
    state: State,
    events: Events,
    phase: Phase,
    reopen: Option<Arc<Reopen>>,
}

impl DocumentReader {
    /// Prepares to read a document.
    ///
    /// # Errors
    ///
    /// `pgnx:PGNX0002` for options that need the whole document: XInclude, and
    /// leaving out unknown entities. Errors of the input.
    pub fn new(input: Box<dyn Read + Send>, options: &ParseOptions) -> Result<Self> {
        if options.xinclude || options.skip_unknown_entities {
            return Err(Error::unsupported("XInclude and skipped entities need the whole document"));
        }
        Ok(Self {
            budget: options.budget(),
            feed: Feed::new(input)?,
            window: String::new(),
            position: 0,
            start: Location { line: 1, column: 1 },
            state: State::new(options),
            events: Events::default(),
            phase: Phase::Prolog,
            reopen: None,
            options: options.clone(),
        })
    }

    /// Sets how to read the same document again from another place. Then parts
    /// that are needed several times do not have to be in memory.
    #[must_use]
    pub fn reopening(mut self, reopen: Arc<Reopen>) -> Self {
        self.reopen = Some(reopen);
        self
    }

    /// The same reader with another input.
    fn with_input(&self, input: Box<dyn Read + Send>) -> Self {
        Self {
            options: self.options.clone(),
            budget: self.options.budget(),
            feed: self.feed.resumed(input),
            window: self.window.clone(),
            position: self.position,
            start: self.start,
            state: self.state.clone(),
            events: self.events.clone(),
            phase: self.phase,
            reopen: self.reopen.clone(),
        }
    }

    /// Reads more text after what was parsed.
    fn refill(&mut self) -> Result<()> {
        let parsed = self.window.get(..self.position).unwrap_or_default();
        self.start = after(self.start, parsed);
        self.state.move_by(self.position, self.start.line as u32);
        self.window.drain(..self.position);
        self.position = 0;
        // What is incomplete is looked at again, so more is read each time.
        let amount = self.window.len();
        self.feed.fill(&mut self.window, amount, &self.budget)?;
        if self.phase == Phase::Prolog {
            self.state.version = self.feed.version();
        }
        Ok(())
    }

    /// Parses some more of the document.
    fn advance(&mut self) -> Result<()> {
        let rest = self.window.get(self.position..).unwrap_or_default();
        let ended = self.feed.at_end();
        let complete = match self.phase {
            Phase::Prolog => prolog_is_complete(rest),
            Phase::Start | Phase::Content => complete_item(rest, false).is_some(),
            Phase::Epilog => false,
            Phase::Done => return Ok(()),
        };
        if !complete && !ended {
            return self.refill();
        }
        let mut parser = Parser {
            options: &self.options,
            sink: &mut self.events,
            budget: &self.budget,
            main_text: &self.window,
            main_start: self.start,
            s: &mut self.state,
        };
        let mut c = Cursor::new(&self.window, Origin::Main);
        c.pos = self.position;
        match self.phase {
            Phase::Prolog => {
                parser.prolog(&mut c)?;
                self.phase = Phase::Start;
            }
            Phase::Epilog => {
                parser.epilog(&mut c)?;
                self.phase = Phase::Done;
            }
            _ => {
                if self.phase == Phase::Start {
                    parser.start_tag(&mut c)?;
                    self.phase = Phase::Content;
                }
                for _ in 0..BATCH {
                    if parser.s.is_outside() {
                        self.phase = Phase::Epilog;
                        break;
                    }
                    let Some(end) = complete_item(c.rest(), ended) else { break };
                    let mut piece = Cursor::new(&self.window[..c.pos + end], Origin::Main);
                    piece.pos = c.pos;
                    parser.item_in_element(&mut piece)?;
                    c.pos = piece.pos;
                }
            }
        }
        self.position = c.pos;
        Ok(())
    }
}

impl NodeSource for DocumentReader {
    fn next_event(&mut self) -> Result<Option<NodeEvent>> {
        loop {
            if let Some(event) = self.events.ready.pop_front() {
                return Ok(Some(event));
            }
            if self.phase == Phase::Done {
                return Ok(None);
            }
            self.advance()?;
        }
    }

    fn unparsed_entities(&self) -> Vec<(String, UnparsedEntity)> {
        self.events.unparsed.clone()
    }

    fn spent(&self) -> u64 {
        self.budget.spent()
    }

    fn checkpoint(&self) -> Option<Box<dyn Resume>> {
        if self.feed.is_whole() || self.reopen.is_none() {
            return None;
        }
        Some(Box::new(Checkpoint(self.with_input(Box::new(std::io::empty())))))
    }
}

/// A reader without its input.
struct Checkpoint(DocumentReader);

impl Resume for Checkpoint {
    fn resume(&self) -> Result<Box<dyn NodeSource>> {
        let Some(reopen) = &self.0.reopen else {
            return Err(Error::unsupported("the document can only be read once"));
        };
        let input = reopen(self.0.feed.taken())
            .map_err(|e| Error::new("FODC0002", format!("the document cannot be read again: {e}")))?;
        Ok(Box::new(self.0.with_input(input)))
    }
}

impl std::fmt::Debug for DocumentReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentReader").field("line", &self.start.line).field("phase", &self.phase).finish()
    }
}

/// Where a place is that follows some text.
fn after(start: Location, text: &str) -> Location {
    match text.rfind('\n') {
        Some(last) => Location {
            line: start.line + text.bytes().filter(|b| *b == b'\n').count(),
            column: text.get(last + 1..).map_or(0, |t| t.chars().count()) + 1,
        },
        None => Location { line: start.line, column: start.column + text.chars().count() },
    }
}

/// Whether the text has the whole prolog, up to the document element. What is
/// wrong in it does not matter here.
fn prolog_is_complete(text: &str) -> bool {
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(is_xml_whitespace);
        let end = if let Some(comment) = rest.strip_prefix("<!--") {
            comment.find("-->").map(|i| i + 7)
        } else if rest.starts_with("<?") {
            rest.find("?>").map(|i| i + 2)
        } else if rest.starts_with("<!DOCTYPE") {
            end_of_doctype(rest)
        } else {
            return !(rest.is_empty() || "<!DOCTYPE".starts_with(rest) || "<!--".starts_with(rest));
        };
        match end.and_then(|end| rest.get(end..)) {
            Some(after) => rest = after,
            None => return false,
        }
    }
}

/// The length of a document type declaration.
fn end_of_doctype(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut in_subset = false;
    let mut in_declaration = false;
    let skip = |i: usize, delimiter: &str| text.get(i..)?.find(delimiter).map(|found| i + found + delimiter.len());
    while let Some(byte) = bytes.get(i) {
        let rest = bytes.get(i..).unwrap_or_default();
        i = match byte {
            b'<' if rest.starts_with(b"<!--") => skip(i + 4, "-->")?,
            b'<' if rest.starts_with(b"<?") => skip(i, "?>")?,
            b'<' => {
                in_declaration = in_subset;
                i + 1
            }
            b'"' if !in_subset || in_declaration => skip(i + 1, "\"")?,
            b'\'' if !in_subset || in_declaration => skip(i + 1, "'")?,
            b'[' if !in_subset => {
                in_subset = true;
                i + 1
            }
            b']' if in_subset && !in_declaration => {
                in_subset = false;
                i + 1
            }
            b'>' if !in_subset => return Some(i + 1),
            b'>' => {
                in_declaration = false;
                i + 1
            }
            _ => i + 1,
        };
    }
    None
}

/// How much of the text can be parsed as the next item in an element. `None` if
/// the item goes on after the text, which cannot be if it is the rest of the
/// document.
fn complete_item(text: &str, is_rest: bool) -> Option<usize> {
    let all = text.len();
    if is_rest {
        return Some(all);
    }
    let found = if let Some(comment) = text.strip_prefix("<!--") {
        // Two hyphens end it, or are an error.
        comment.find("--").is_some_and(|i| i + 2 < comment.len())
    } else if let Some(data) = text.strip_prefix("<![CDATA[") {
        data.contains("]]>")
    } else if text.starts_with("<?") {
        text.contains("?>")
    } else if text.starts_with("</") {
        text.contains('>')
    } else if text.starts_with("<!") {
        !("<![CDATA[".starts_with(text) || "<!--".starts_with(text))
    } else if let Some(tag) = text.strip_prefix('<') {
        ends_tag(tag)
    } else if let Some(reference) = text.strip_prefix('&') {
        reference.contains(|c: char| matches!(c, ';' | '<' | '&') || is_xml_whitespace(c))
    } else {
        let end = text.find(['<', '&']);
        // The text can go on with what is not allowed after these.
        let end = end.unwrap_or_else(|| text.trim_end_matches(']').len().max(all.saturating_sub(2)));
        return (end > 0).then_some(end);
    };
    found.then_some(all)
}

fn ends_tag(tag: &str) -> bool {
    let mut quote = None;
    for byte in tag.bytes() {
        match (quote, byte) {
            (None, b'>' | b'<') => return true,
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(q), _) if q == byte => quote = None,
            _ => {}
        }
    }
    false
}

/// Keeps events until somebody wants them.
#[derive(Clone, Default)]
struct Events {
    ready: VecDeque<NodeEvent>,
    text: String,
    entity_base: Option<String>,
    line: Option<u32>,
    unparsed: Vec<(String, UnparsedEntity)>,
}

impl Events {
    fn push(&mut self, event: NodeEvent) -> Result<()> {
        if !self.text.is_empty() {
            self.ready.push_back(NodeEvent::Text(std::mem::take(&mut self.text)));
        }
        self.ready.push_back(event);
        Ok(())
    }
}

impl Sink for Events {
    fn start_element(
        &mut self,
        name: QName,
        namespaces: &[(Option<&str>, &str)],
        attributes: Vec<Attribute>,
    ) -> Result<()> {
        let start = StartEvent {
            name,
            namespaces: namespaces.iter().map(|(p, u)| (p.map(str::to_owned), (*u).to_owned())).collect(),
            attributes: attributes.into_iter().map(|a| (a.name, a.value, a.ty)).collect(),
            entity_base: self.entity_base.take(),
            line: self.line.take(),
        };
        self.push(NodeEvent::Start(Box::new(start)))
    }

    fn end_element(&mut self) -> Result<()> {
        self.push(NodeEvent::End)
    }

    fn text(&mut self, text: &str) -> Result<()> {
        self.text.push_str(text);
        Ok(())
    }

    fn comment(&mut self, text: &str) -> Result<()> {
        self.push(NodeEvent::Comment(text.to_owned()))
    }

    fn processing_instruction(&mut self, target: &str, data: &str) -> Result<()> {
        let entity_base = self.entity_base.take();
        self.push(NodeEvent::ProcessingInstruction { target: target.to_owned(), data: data.to_owned(), entity_base })
    }

    fn line(&mut self, line: u32) {
        self.line = Some(line);
    }

    fn entity_base_uri(&mut self, uri: &str) -> Result<()> {
        self.entity_base = Some(uri.to_owned());
        Ok(())
    }

    fn unparsed_entity(&mut self, name: &str, entity: UnparsedEntity) -> Result<()> {
        self.unparsed.push((name.to_owned(), entity));
        Ok(())
    }
}
