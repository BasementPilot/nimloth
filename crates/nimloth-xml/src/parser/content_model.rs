//! Content models of element type declarations (XML 1.0 §3.2).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use nimloth_xdm::{Result, WorkBudget};

/// The content that an element type declaration allows.
#[derive(Clone)]
pub(crate) enum Content {
    Empty,
    Any,
    /// Text, mixed with elements of these types.
    Mixed(Vec<String>),
    /// Elements in the order that the model allows.
    Children(Model),
}

/// A part of the automaton of a model, with its first and last state.
#[derive(Clone, Copy)]
pub(crate) struct Fragment {
    start: u32,
    end: u32,
}

#[derive(Clone, Default)]
struct State {
    /// States that are reached without an element.
    free: Vec<u32>,
    /// The element that leads to another state.
    step: Option<(String, u32)>,
}

/// How often a particle may occur.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Occurrence {
    Once,
    Optional,
    ZeroOrMore,
    OneOrMore,
}

/// Builds the automaton of a model from the inside out.
#[derive(Default)]
pub(crate) struct ModelBuilder {
    states: Vec<State>,
}

impl ModelBuilder {
    fn state(&mut self) -> u32 {
        self.states.push(State::default());
        (self.states.len() - 1) as u32
    }

    fn link(&mut self, from: u32, to: u32) {
        if let Some(state) = self.states.get_mut(from as usize) {
            state.free.push(to);
        }
    }

    pub fn element(&mut self, name: &str) -> Fragment {
        let (start, end) = (self.state(), self.state());
        if let Some(state) = self.states.get_mut(start as usize) {
            state.step = Some((name.to_owned(), end));
        }
        Fragment { start, end }
    }

    pub fn occurring(&mut self, inner: Fragment, occurrence: Occurrence) -> Fragment {
        if occurrence == Occurrence::Once {
            return inner;
        }
        let (start, end) = (self.state(), self.state());
        self.link(start, inner.start);
        self.link(inner.end, end);
        if occurrence != Occurrence::OneOrMore {
            self.link(start, end);
        }
        if occurrence != Occurrence::Optional {
            self.link(inner.end, inner.start);
        }
        Fragment { start, end }
    }

    /// A group; `choice` unless it is a sequence.
    pub fn group(&mut self, members: &[Fragment], choice: bool) -> Fragment {
        let (start, end) = (self.state(), self.state());
        if choice {
            for member in members {
                self.link(start, member.start);
                self.link(member.end, end);
            }
            return Fragment { start, end };
        }
        let mut last = start;
        for member in members {
            self.link(last, member.start);
            last = member.end;
        }
        self.link(last, end);
        Fragment { start, end }
    }

    pub fn finish(self, whole: Fragment) -> Model {
        Model { states: self.states, whole, sets: Vec::new(), known: HashMap::new() }
    }
}

/// A set of states of the automaton.
#[derive(Clone)]
struct Set {
    states: Arc<[u32]>,
    next: HashMap<String, Position>,
}

/// Where an element's content is in the model. Models need not be
/// deterministic, so there can be several states at a time.
#[derive(Clone)]
pub(crate) enum Position {
    /// Nothing can follow.
    Nowhere,
    Known(usize),
    /// Beyond the limit for known sets.
    Other(Arc<[u32]>),
}

#[derive(Clone)]
pub(crate) struct Model {
    states: Vec<State>,
    whole: Fragment,
    /// The sets of states that occurred so far.
    sets: Vec<Set>,
    known: HashMap<Arc<[u32]>, usize>,
}

impl Model {
    const MAX_KNOWN: usize = 1000;

    pub fn start(&mut self, budget: &WorkBudget) -> Result<Position> {
        // The first set is always that of the start.
        if !self.sets.is_empty() {
            return Ok(Position::Known(0));
        }
        self.closure(vec![self.whole.start], budget)
    }

    /// All that is reached from `pending` without an element.
    fn closure(&mut self, mut pending: Vec<u32>, budget: &WorkBudget) -> Result<Position> {
        let mut seen: HashSet<u32> = pending.iter().copied().collect();
        let mut found = Vec::new();
        while let Some(id) = pending.pop() {
            let Some(state) = self.states.get(id as usize) else { continue };
            if state.step.is_some() || id == self.whole.end {
                found.push(id);
            }
            pending.extend(state.free.iter().copied().filter(|next| seen.insert(*next)));
        }
        budget.spend_items(seen.len())?;
        if found.is_empty() {
            return Ok(Position::Nowhere);
        }
        found.sort_unstable();
        let states: Arc<[u32]> = Arc::from(found);
        if let Some(known) = self.known.get(&states) {
            return Ok(Position::Known(*known));
        }
        if self.sets.len() >= Self::MAX_KNOWN {
            return Ok(Position::Other(states));
        }
        self.known.insert(Arc::clone(&states), self.sets.len());
        self.sets.push(Set { states, next: HashMap::new() });
        Ok(Position::Known(self.sets.len() - 1))
    }

    fn states_at(&self, position: &Position) -> Arc<[u32]> {
        match position {
            Position::Nowhere => Arc::from([]),
            Position::Known(i) => self.sets.get(*i).map_or_else(|| Arc::from([]), |s| Arc::clone(&s.states)),
            Position::Other(states) => Arc::clone(states),
        }
    }

    /// The position after a child `name`.
    pub fn advance(&mut self, position: &Position, name: &str, budget: &WorkBudget) -> Result<Position> {
        if let Position::Known(i) = position {
            if let Some(next) = self.sets.get(*i).and_then(|s| s.next.get(name)) {
                return Ok(next.clone());
            }
        }
        let states = self.states_at(position);
        budget.spend_items(states.len())?;
        let steps = states.iter().filter_map(|i| self.states.get(*i as usize)?.step.as_ref());
        let targets: Vec<u32> = steps.filter(|(element, _)| element == name).map(|(_, to)| *to).collect();
        let next = self.closure(targets, budget)?;
        if let (Position::Known(i), false) = (position, matches!(next, Position::Nowhere)) {
            if let Some(set) = self.sets.get_mut(*i) {
                set.next.insert(name.to_owned(), next.clone());
            }
        }
        Ok(next)
    }

    /// Whether the content may end here.
    pub fn is_complete(&self, position: &Position) -> bool {
        self.states_at(position).contains(&self.whole.end)
    }

    /// The elements that may come next, for messages.
    pub fn expected(&self, position: &Position) -> String {
        const SHOWN: usize = 5;
        let states = self.states_at(position);
        let mut names: Vec<&str> = Vec::new();
        for (name, _) in states.iter().filter_map(|i| self.states.get(*i as usize)?.step.as_ref()) {
            if names.len() > SHOWN {
                break;
            }
            if !names.contains(&name.as_str()) {
                names.push(name);
            }
        }
        let more = names.len() > SHOWN;
        names.truncate(SHOWN);
        match (names.is_empty(), more) {
            (true, _) => "no more elements".to_owned(),
            (false, true) => format!("<{}> or others", names.join(">, <")),
            (false, false) => format!("<{}>", names.join(">, <")),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn accepts(model: &mut Model, children: &str) -> bool {
        let budget = WorkBudget::unlimited();
        let mut at = model.start(&budget).unwrap();
        for child in children.chars() {
            at = model.advance(&at, &child.to_string(), &budget).unwrap();
        }
        model.is_complete(&at)
    }

    #[test]
    fn models_that_are_not_deterministic() {
        // (a | b)*, a, (a | b), ..., with more sets than are kept.
        fn either(b: &mut ModelBuilder) -> Fragment {
            let members = [b.element("a"), b.element("b")];
            b.group(&members, true)
        }
        let mut b = ModelBuilder::default();
        let first = either(&mut b);
        let mut parts = vec![b.occurring(first, Occurrence::ZeroOrMore), b.element("a")];
        for _ in 0..12 {
            parts.push(either(&mut b));
        }
        let whole = b.group(&parts, false);
        let mut model = b.finish(whole);
        let mut bits = 0x2545_F491_u64;
        for _ in 0..4000 {
            bits = bits.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let text: String = (0..20).map(|i| if bits >> (i + 20) & 1 == 1 { 'a' } else { 'b' }).collect();
            assert_eq!(accepts(&mut model, &text), text.as_bytes()[7] == b'a', "{text}");
        }
        assert_eq!(model.sets.len(), Model::MAX_KNOWN);
        assert!(!accepts(&mut model, "aaaa"));
    }
}
