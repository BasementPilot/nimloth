//! Content models (XSD 1.1 Part 1 §3.4.4, §3.8, §3.9).
//!
//! A particle is compiled to a small program. The state of a match is the
//! set of elements and wildcards that can match the next child, each with
//! the values of the occurrence counters. Loops that do not need to count
//! (`?`, `*`, `+`) have no counter, so models without other occurrence
//! bounds run as precomputed finite automata.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use pegnix_xdm::{Error, QName, Result};

use crate::model::{Components, ContentType, ElementId, OpenContent, Particle, Term};
use crate::wildcard::{Namespace, Process, Wildcard};

/// What a child element was matched by.
#[derive(Clone, Debug)]
pub(crate) enum Attribution {
    Element(ElementId),
    Wildcard(Arc<Wildcard>),
}

/// An element declaration or wildcard of the model.
struct Leaf {
    /// Names matched by an element term: its own and its substitutes.
    names: Arc<HashMap<QName, ElementId>>,
    wildcard: Option<Arc<Wildcard>>,
}

#[derive(Debug)]
enum Inst {
    Leaf(usize),
    /// Continue at every target.
    Split(Vec<usize>),
    Init(usize),
    /// End of a counted loop body that starts at `body`.
    Loop {
        counter: usize,
        min: u32,
        max: Option<u32>,
        body: usize,
    },
    Accept,
}

type Counters = Vec<u32>;

/// Positions that can match the next child.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Positions {
    /// (program counter of a leaf, counters), sorted.
    configurations: Vec<(u32, Counters)>,
    accepts: bool,
}

/// The state of matching the children of one element.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum State {
    Sequence(Arc<Positions>),
    /// How often each member of an `all` group occurred.
    All(Vec<u32>),
    /// Within suffix open content.
    Suffix,
}

enum Body {
    /// `minimums` are the minimum occurrences of the counted loops.
    Program {
        code: Vec<Inst>,
        minimums: Vec<u32>,
        start: Arc<Positions>,
        follow: Vec<Arc<Positions>>,
    },
    All {
        members: Vec<(usize, u32, Option<u32>)>,
        optional: bool,
    },
}

/// A compiled content model.
pub(crate) struct Model {
    leaves: Vec<Leaf>,
    body: Body,
    open: Option<OpenContent>,
}

/// The largest number of states explored by the static checks.
const MAX_STATES: usize = 100_000;
/// The largest size of a compiled model.
const MAX_CODE: usize = 1_000_000;
/// The largest total size of the tabulated positions of a model.
const MAX_TABLE: usize = 1_000_000;
/// The largest number of simultaneous configurations of a model with
/// counters, beyond one for each instruction.
const MAX_CONFIGURATIONS: usize = 20_000;

fn too_complex() -> Error {
    Error::limit("the content model is too complex")
}

/// Takes `amount` from a budget.
pub(crate) fn charge(work: &mut usize, amount: usize) -> Result<()> {
    *work = work.checked_sub(amount).ok_or_else(too_complex)?;
    Ok(())
}

struct Compiler<'a> {
    schema: &'a Components,
    /// Names excluded by `##definedSibling`.
    siblings: &'a [QName],
    leaves: Vec<Leaf>,
    code: Vec<Inst>,
    /// The minimum occurrences for each counter.
    minimums: Vec<u32>,
    /// Reduce counter ranges to the smallest with the same choices.
    shrink: bool,
}

impl Compiler<'_> {
    fn leaf(&mut self, term: &Term) -> usize {
        let (names, wildcard) = match term {
            Term::Element(id) => (self.schema.names_of(*id), None),
            Term::Wildcard(w) => (Arc::default(), Some(self.resolve_siblings(w))),
            _ => (Arc::default(), None),
        };
        self.leaves.push(Leaf { names, wildcard });
        self.leaves.len() - 1
    }

    fn resolve_siblings(&self, w: &Arc<Wildcard>) -> Arc<Wildcard> {
        if !w.not_sibling {
            return Arc::clone(w);
        }
        let mut w = (**w).clone();
        w.not_names.extend(self.siblings.iter().filter(|n| w.namespaces.allows(n.namespace())).cloned());
        Arc::new(w)
    }

    fn push(&mut self, inst: Inst) -> Result<usize> {
        if self.code.len() >= MAX_CODE {
            return Err(too_complex());
        }
        self.code.push(inst);
        Ok(self.code.len() - 1)
    }

    fn patch(&mut self, at: usize, targets: Vec<usize>) {
        if let Some(inst) = self.code.get_mut(at) {
            *inst = Inst::Split(targets);
        }
    }

    fn particle(&mut self, p: &Particle) -> Result<()> {
        if p.max == Some(0) {
            return Ok(());
        }
        // An emptiable body satisfies any minimum without consuming.
        let nullable = Particle { min: 1, ..p.clone() }.is_emptiable();
        let min = if nullable { 0 } else { p.min };
        // After one iteration such a loop can be repeated and left, just like
        // an unbounded one; further iterations only lose choices. So it has
        // conflicts exactly if the unbounded loop has.
        let max = if self.shrink && min <= 1 && p.max != Some(1) { None } else { p.max };
        match (min, max) {
            (1, Some(1)) => self.term(&p.term)?,
            (0, Some(1)) => {
                let split = self.push(Inst::Accept)?;
                self.term(&p.term)?;
                let end = self.code.len();
                self.patch(split, vec![split + 1, end]);
            }
            (0 | 1, None) => {
                let split = if min == 0 { Some(self.push(Inst::Accept)?) } else { None };
                let body = self.code.len();
                self.term(&p.term)?;
                let back = self.push(Inst::Accept)?;
                self.patch(back, vec![body, back + 1]);
                if let Some(split) = split {
                    self.patch(split, vec![body, back + 1]);
                }
            }
            (min, max) => {
                let (min, max) = if self.shrink { shrink(min, max) } else { (min, max) };
                let split = if min == 0 { Some(self.push(Inst::Accept)?) } else { None };
                let counter = self.minimums.len();
                self.minimums.push(min);
                self.push(Inst::Init(counter))?;
                let body = self.code.len();
                self.term(&p.term)?;
                self.push(Inst::Loop { counter, min, max, body })?;
                if let Some(split) = split {
                    let end = self.code.len();
                    self.patch(split, vec![split + 1, end]);
                }
            }
        }
        Ok(())
    }

    fn term(&mut self, term: &Term) -> Result<()> {
        match term {
            Term::Element(_) | Term::Wildcard(_) => {
                let leaf = self.leaf(term);
                self.push(Inst::Leaf(leaf))?;
            }
            Term::Sequence(items) => {
                for p in items.iter() {
                    self.particle(p)?;
                }
            }
            // An `all` group inside other groups is rejected by the schema
            // reader; treating it as a choice keeps this total.
            Term::Choice(items) | Term::All(items) => {
                let split = self.push(Inst::Accept)?;
                let mut targets = Vec::new();
                let mut jumps = Vec::new();
                for p in items.iter() {
                    targets.push(self.code.len());
                    self.particle(p)?;
                    jumps.push(self.push(Inst::Accept)?);
                }
                let end = self.code.len();
                self.patch(split, targets);
                for j in jumps {
                    self.patch(j, vec![end]);
                }
            }
        }
        Ok(())
    }
}

/// The smallest occurrence range that passes through the same kinds of
/// states: must repeat, may repeat or leave, must leave.
fn shrink(min: u32, max: Option<u32>) -> (u32, Option<u32>) {
    let low = min.min(2);
    match max {
        None => (low, None),
        Some(max) if max == min => (low, Some(low)),
        Some(max) => (low, Some(low + (max - min).min(2))),
    }
}

impl Model {
    /// Compiles complex content.
    pub(crate) fn new(schema: &Components, content: &ContentType, work: &mut usize) -> Result<Option<Model>> {
        Self::compile(schema, content, false, work)
    }

    fn compile(schema: &Components, content: &ContentType, shrink: bool, work: &mut usize) -> Result<Option<Model>> {
        let ContentType::Complex { particle, open, .. } = content else {
            return Ok(None);
        };
        let (mut elements, mut excludes) = (HashSet::new(), open.as_ref().is_some_and(|o| o.wildcard.not_sibling));
        particle.visit_terms(&mut |p| match &p.term {
            Term::Element(id) => drop(elements.insert(*id)),
            Term::Wildcard(w) => excludes |= w.not_sibling,
            _ => {}
        });
        let mut siblings: Vec<QName> = Vec::new();
        for id in elements.into_iter().filter(|_| excludes) {
            siblings.extend(schema.names_of(id).keys().cloned());
        }
        let copies = if excludes { siblings.len() } else { 0 };
        let mut compiler = Compiler {
            schema,
            siblings: &siblings,
            leaves: Vec::new(),
            code: Vec::new(),
            minimums: Vec::new(),
            shrink,
        };
        let open =
            open.as_ref().map(|o| OpenContent { suffix: o.suffix, wildcard: compiler.resolve_siblings(&o.wildcard) });
        if let Term::All(items) = &particle.term {
            let members = items.iter().map(|p| (compiler.leaf(&p.term), p.min, p.max)).collect();
            let body = Body::All { members, optional: particle.min == 0 };
            return Ok(Some(Model { leaves: compiler.leaves, body, open }));
        }
        compiler.particle(particle)?;
        compiler.push(Inst::Accept)?;
        let wildcards = compiler.leaves.iter().filter(|l| l.wildcard.is_some()).count();
        charge(work, compiler.code.len() + wildcards.saturating_mul(copies))?;
        let Compiler { leaves, code, minimums, .. } = compiler;
        let mut model =
            Model { leaves, body: Body::Program { code, minimums, start: Arc::default(), follow: Vec::new() }, open };
        model.prepare(work)?;
        Ok(Some(model))
    }

    /// Computes the start positions and, for models without counters, the
    /// positions after each leaf.
    fn prepare(&mut self, work: &mut usize) -> Result<()> {
        let Body::Program { code, minimums, .. } = &self.body else { return Ok(()) };
        let start = closure(code, minimums, [(0, vec![0; minimums.len()])], work)?;
        let mut follow = Vec::new();
        if minimums.is_empty() {
            // The positions after a leaf only depend on where it continues.
            let mut known: HashMap<usize, Arc<Positions>> = HashMap::new();
            let none = Arc::new(Positions::default());
            let mut left = MAX_TABLE;
            for (pc, inst) in code.iter().enumerate() {
                if !matches!(inst, Inst::Leaf(_)) {
                    follow.push(Arc::clone(&none));
                    continue;
                }
                let mut next = pc + 1;
                while let Some(Inst::Split(targets)) = code.get(next) {
                    let [target] = targets.as_slice() else { break };
                    next = *target;
                }
                let positions = match known.get(&next) {
                    Some(positions) => Arc::clone(positions),
                    None => {
                        let available = left.min(*work);
                        let mut rest = available;
                        let Ok(positions) = closure(code, minimums, [(next, Vec::new())], &mut rest) else {
                            // Too large to tabulate: computed on demand.
                            follow.clear();
                            break;
                        };
                        left -= available - rest;
                        charge(work, available - rest)?;
                        let positions = Arc::new(positions);
                        known.insert(next, Arc::clone(&positions));
                        positions
                    }
                };
                follow.push(positions);
            }
        }
        if let Body::Program { start: s, follow: f, .. } = &mut self.body {
            *s = Arc::new(start);
            *f = follow;
        }
        Ok(())
    }

    pub(crate) fn start(&self) -> State {
        match &self.body {
            Body::Program { start, .. } => State::Sequence(Arc::clone(start)),
            Body::All { members, .. } => State::All(vec![0; members.len()]),
        }
    }

    /// Whether the children so far are valid without further elements.
    pub(crate) fn accepts(&self, state: &State) -> bool {
        match (&self.body, state) {
            (_, State::Suffix) => true,
            (_, State::Sequence(p)) => p.accepts,
            (Body::All { members, optional }, State::All(counts)) => {
                (*optional && counts.iter().all(|c| *c == 0))
                    || members.iter().zip(counts).all(|((_, min, _), count)| count >= min)
            }
            _ => false,
        }
    }

    /// Finds what matches `name` among candidate leaves: element
    /// declarations take precedence over wildcards (§3.8.4.1).
    fn select<T>(
        &self,
        schema: &Components,
        name: &QName,
        candidates: impl Iterator<Item = (usize, T)>,
    ) -> Option<(Attribution, Vec<T>)> {
        let mut element = None;
        let mut wildcard: Option<Arc<Wildcard>> = None;
        let (mut elements, mut wildcards) = (Vec::new(), Vec::new());
        for (leaf, tag) in candidates {
            let Some(leaf) = self.leaves.get(leaf) else { continue };
            if let Some(id) = leaf.names.get(name) {
                element.get_or_insert(*id);
                elements.push(tag);
            } else if element.is_none() {
                if let Some(w) = leaf.wildcard.as_ref().filter(|w| w.allows(name, || schema.is_global_element(name))) {
                    wildcard.get_or_insert_with(|| Arc::clone(w));
                    wildcards.push(tag);
                }
            }
        }
        match (element, wildcard) {
            (Some(id), _) => Some((Attribution::Element(id), elements)),
            (None, Some(w)) => Some((Attribution::Wildcard(w), wildcards)),
            _ => None,
        }
    }

    fn advance(
        &self,
        schema: &Components,
        state: &State,
        name: &QName,
        work: &mut usize,
    ) -> Result<Option<(State, Attribution)>> {
        match (&self.body, state) {
            (Body::Program { code, minimums, follow, .. }, State::Sequence(positions)) => {
                charge(work, positions.configurations.len())?;
                let candidates =
                    positions.configurations.iter().filter_map(|(pc, counters)| match code.get(*pc as usize) {
                        Some(Inst::Leaf(leaf)) => Some((*leaf, (*pc as usize, counters))),
                        _ => None,
                    });
                let Some((attribution, matched)) = self.select(schema, name, candidates) else {
                    return Ok(None);
                };
                if let ([(pc, _)], false) = (matched.as_slice(), follow.is_empty()) {
                    if let Some(next) = follow.get(*pc) {
                        return Ok(Some((State::Sequence(Arc::clone(next)), attribution)));
                    }
                }
                let starts = matched.into_iter().map(|(pc, counters)| (pc + 1, counters.clone()));
                let next = closure(code, minimums, starts, work)?;
                Ok(Some((State::Sequence(Arc::new(next)), attribution)))
            }
            (Body::All { members, .. }, State::All(counts)) => {
                charge(work, members.len())?;
                let candidates = members
                    .iter()
                    .zip(counts)
                    .enumerate()
                    .filter(|(_, ((_, _, max), count))| max.is_none_or(|m| **count < m))
                    .map(|(i, ((leaf, _, _), _))| (*leaf, i));
                let Some((attribution, matched)) = self.select(schema, name, candidates) else {
                    return Ok(None);
                };
                let mut counts = counts.clone();
                if let Some(index) = matched.first() {
                    // Counting beyond the minimum only matters if there is
                    // a maximum.
                    let (_, min, max) = members[*index];
                    counts[*index] = (counts[*index] + 1).min(max.unwrap_or(min.max(1)));
                }
                Ok(Some((State::All(counts), attribution)))
            }
            _ => Ok(None),
        }
    }

    /// Matches one more child element.
    pub(crate) fn step(
        &self,
        schema: &Components,
        state: &State,
        name: &QName,
        work: &mut usize,
    ) -> Result<Option<(State, Attribution)>> {
        if *state != State::Suffix {
            if let Some(next) = self.advance(schema, state, name, work)? {
                return Ok(Some(next));
            }
        }
        let Some(open) = &self.open else { return Ok(None) };
        if !open.wildcard.allows(name, || schema.is_global_element(name)) {
            return Ok(None);
        }
        let next = if !open.suffix {
            state.clone()
        } else if self.accepts(state) {
            State::Suffix
        } else {
            return Ok(None);
        };
        Ok(Some((next, Attribution::Wildcard(Arc::clone(&open.wildcard)))))
    }

    /// The names that could come next, for error messages.
    pub(crate) fn expected(&self, schema: &Components, state: &State) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for leaf in self.candidates(state) {
            let text = match &leaf.wildcard {
                Some(_) => "any element".to_owned(),
                None => leaf.names.keys().map(QName::readable).min().unwrap_or_default(),
            };
            if !text.is_empty() && !out.contains(&text) {
                out.push(text);
            }
            if out.len() >= 10 {
                out.push("...".to_owned());
                break;
            }
        }
        let _ = schema;
        out
    }

    /// The leaves that can match in `state`.
    fn candidates(&self, state: &State) -> Vec<&Leaf> {
        match (&self.body, state) {
            (Body::Program { code, .. }, State::Sequence(p)) => p
                .configurations
                .iter()
                .filter_map(|(pc, _)| match code.get(*pc as usize) {
                    Some(Inst::Leaf(l)) => self.leaves.get(*l),
                    _ => None,
                })
                .collect(),
            (Body::All { members, .. }, State::All(counts)) => members
                .iter()
                .zip(counts)
                .filter(|((_, _, max), count)| max.is_none_or(|m| **count < m))
                .filter_map(|((leaf, _, _), _)| self.leaves.get(*leaf))
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Follows the program from `starts` without consuming an element.
fn closure(
    code: &[Inst],
    minimums: &[u32],
    starts: impl IntoIterator<Item = (usize, Counters)>,
    work: &mut usize,
) -> Result<Positions> {
    let mut out = Positions::default();
    // Loops entered without consuming since: re-entering one would be an
    // empty iteration, which never adds matches.
    let mut pending: Vec<(usize, Counters, Vec<usize>)> =
        starts.into_iter().map(|(pc, counters)| (pc, counters, Vec::new())).collect();
    let mut seen: HashSet<(usize, Counters, Vec<usize>)> = HashSet::new();
    while let Some((pc, counters, entered)) = pending.pop() {
        charge(work, 1)?;
        if !seen.insert((pc, counters.clone(), entered.clone())) {
            continue;
        }
        if seen.len() > MAX_CONFIGURATIONS + code.len() {
            return Err(too_complex());
        }
        match code.get(pc) {
            Some(Inst::Leaf(_)) => out.configurations.push((pc as u32, counters)),
            Some(Inst::Split(targets)) => {
                charge(work, targets.len())?;
                pending.extend(targets.iter().rev().map(|t| (*t, counters.clone(), entered.clone())));
            }
            Some(Inst::Init(c)) => {
                let (mut counters, mut entered) = (counters, entered);
                counters[*c] = 0;
                if !entered.contains(c) {
                    entered.push(*c);
                }
                pending.push((pc + 1, counters, entered));
            }
            Some(Inst::Loop { counter, min, max, body }) => {
                if entered.contains(counter) {
                    continue;
                }
                let mut counters = counters;
                // Without a maximum, counting past the minimum is useless.
                let count = counters[*counter] + 1;
                counters[*counter] = if max.is_none() { count.min(*min) } else { count };
                if count >= *min {
                    let mut left = counters.clone();
                    left[*counter] = 0;
                    pending.push((pc + 1, left, entered.clone()));
                }
                if max.is_none_or(|m| count < m) {
                    let mut entered = entered;
                    entered.push(*counter);
                    pending.push((*body, counters, entered));
                }
            }
            Some(Inst::Accept) => out.accepts = true,
            None => {}
        }
    }
    out.configurations.sort_unstable();
    out.configurations.dedup();
    if !minimums.is_empty() && out.configurations.len() > 1 {
        charge(work, out.configurations.len())?;
        let mut kept: Vec<(u32, Counters)> = Vec::new();
        for (pc, counters) in std::mem::take(&mut out.configurations) {
            let mut recent = kept.iter().rev().take(COMPARED).take_while(|(p, _)| *p == pc);
            if !recent.any(|(_, c)| covers(minimums, c, &counters)) {
                kept.push((pc, counters));
            }
        }
        out.configurations = kept;
    }
    Ok(out)
}

/// With how many similar states a new one is compared. Leaving out states
/// that others cover only saves work, so this need not be exhaustive.
const COMPARED: usize = 16;

/// Whether everything that can follow at `b` can follow at `a`, the same
/// position with other counters: once a loop may be left, having counted
/// less only leaves more choices.
fn covers(minimums: &[u32], a: &Counters, b: &Counters) -> bool {
    a.iter().zip(b).zip(minimums).all(|((a, b), min)| a == b || (a < b && a.saturating_add(1) >= *min))
}

/// Unique Particle Attribution (§3.8.6.4): no child can be matched by two
/// different particles. An element declaration competing with a wildcard
/// is allowed. Returns a description of the conflict.
pub(crate) fn check_attribution(
    schema: &Components,
    content: &ContentType,
    work: &mut usize,
) -> Result<Option<String>> {
    let Some(model) = Model::compile(schema, content, true, work)? else {
        return Ok(None);
    };
    let Body::Program { code, minimums, follow, .. } = &model.body else {
        let all: Vec<usize> = (0..model.leaves.len()).collect();
        return model.conflict(&all, work);
    };
    let State::Sequence(start) = model.start() else { return Ok(None) };
    // Sets from the table are shared, so comparing addresses is enough.
    let mut tabulated: HashSet<*const Positions> = HashSet::new();
    let mut seen: HashSet<Arc<Positions>> = HashSet::from([Arc::clone(&start)]);
    let mut pending = vec![start];
    while let Some(positions) = pending.pop() {
        charge(work, positions.configurations.len())?;
        let mut by_pc: Vec<(u32, Vec<&Counters>)> = Vec::new();
        for (pc, counters) in &positions.configurations {
            match by_pc.last_mut() {
                Some((last, list)) if last == pc => list.push(counters),
                _ => by_pc.push((*pc, vec![counters])),
            }
        }
        let leaves: Vec<usize> = by_pc
            .iter()
            .filter_map(|(pc, _)| match code.get(*pc as usize) {
                Some(Inst::Leaf(l)) => Some(*l),
                _ => None,
            })
            .collect();
        if let Some(conflict) = model.conflict(&leaves, work)? {
            return Ok(Some(conflict));
        }
        for (pc, list) in by_pc {
            if let Some(next) = follow.get(pc as usize) {
                if tabulated.insert(Arc::as_ptr(next)) {
                    pending.push(Arc::clone(next));
                }
                continue;
            }
            let next = closure(code, minimums, list.into_iter().map(|c| (pc as usize + 1, c.clone())), work)?;
            let next = Arc::new(next);
            if seen.insert(Arc::clone(&next)) {
                if seen.len() > MAX_STATES {
                    return Err(too_complex());
                }
                pending.push(next);
            }
        }
    }
    Ok(None)
}

impl Model {
    fn conflict(&self, leaves: &[usize], work: &mut usize) -> Result<Option<String>> {
        let mut names: HashSet<&QName> = HashSet::new();
        let mut wildcards: Vec<&Wildcard> = Vec::new();
        for leaf in leaves.iter().filter_map(|l| self.leaves.get(*l)) {
            charge(work, leaf.names.len() + wildcards.len())?;
            // The same element is named in every run.
            let twice = leaf.names.keys().filter(|n| !names.insert(*n)).min_by(|a, b| by_name(a, b));
            if let Some(name) = twice {
                return Ok(Some(format!("two particles match the element {}", name.readable())));
            }
            if let Some(w) = &leaf.wildcard {
                if wildcards.iter().any(|other| other.overlaps(w)) {
                    return Ok(Some("two wildcards match the same elements".to_owned()));
                }
                wildcards.push(w);
            }
        }
        Ok(None)
    }

    /// Whether everything that can follow at `b` can follow at `a`.
    /// Elements take precedence over wildcards, so with those more choices
    /// do not mean more valid content.
    fn covers(&self, a: &State, b: &State) -> bool {
        if self.wildcards().next().is_some() {
            return a == b;
        }
        let (Body::Program { minimums, .. }, State::Sequence(a), State::Sequence(b)) = (&self.body, a, b) else {
            return a == b;
        };
        (a.accepts || !b.accepts)
            && a.configurations.len() == b.configurations.len()
            && a.configurations
                .iter()
                .zip(&b.configurations)
                .all(|((pa, ca), (pb, cb))| pa == pb && covers(minimums, ca, cb))
    }

    fn wildcards(&self) -> impl Iterator<Item = &Arc<Wildcard>> {
        self.leaves.iter().filter_map(|l| l.wildcard.as_ref()).chain(self.open.as_ref().map(|o| &o.wildcard))
    }
}

/// A representative name for messages.
fn shown(name: &QName) -> String {
    if name.local_name() == FRESH { "an arbitrary element".to_owned() } else { name.readable() }
}

/// Stands for all names that are not mentioned: NCNames cannot start with a
/// digit, so it never clashes.
const FRESH: &str = "0";

/// A finite set of names that the wildcards and declarations of the models
/// cannot distinguish any further: every other name behaves like one of
/// these.
fn representative_names(schema: &Components, models: [&Model; 2]) -> Vec<QName> {
    let mut names: HashSet<QName> = HashSet::new();
    let mut namespaces: HashSet<Namespace> = HashSet::from([None, Some(Arc::from(FRESH))]);
    let mut defined = false;
    for model in models {
        names.extend(model.leaves.iter().flat_map(|l| l.names.keys().cloned()));
        for w in model.wildcards() {
            names.extend(w.not_names.iter().cloned());
            namespaces.extend(w.namespaces.mentioned().cloned());
            defined |= w.not_defined;
            // Strict and lax wildcards bind to global declarations.
            defined |= w.process != Process::Skip;
        }
    }
    if defined {
        names.extend(schema.element_names.keys().cloned());
    }
    namespaces.extend(names.iter().map(|n| n.namespace().map(Arc::from)));
    let mut out: Vec<QName> = names.into_iter().collect();
    out.extend(namespaces.iter().map(|n| QName::new(n.as_deref(), FRESH)));
    // Work and messages do not depend on the order in hash tables.
    out.sort_by(by_name);
    out
}

fn by_name(a: &QName, b: &QName) -> Ordering {
    (a.namespace(), a.local_name()).cmp(&(b.namespace(), b.local_name()))
}

/// The default binding of an element (§3.4.6.4): a declaration or the mode
/// of a wildcard.
pub(crate) enum Binding {
    Declaration(ElementId),
    Keyword(Process),
}

fn binding(schema: &Components, attribution: &Attribution, name: &QName) -> Binding {
    match attribution {
        Attribution::Element(id) => Binding::Declaration(*id),
        Attribution::Wildcard(w) => match schema.element_names.get(name) {
            Some(id) if w.process != Process::Skip => Binding::Declaration(*id),
            _ => Binding::Keyword(w.process),
        },
    }
}

/// Content Type Restricts, complex content (§3.4.6.4): every sequence of
/// children valid for `derived` is valid for `base`, and each child is
/// bound at least as strictly, which `subsumes` decides for declarations;
/// without it, only the sequences matter. Returns a description of the
/// violation.
pub(crate) fn check_restriction(
    schema: &Components,
    derived: &Model,
    base: &Model,
    subsumes: Option<&dyn Fn(ElementId, ElementId) -> Option<String>>,
    work: &mut usize,
) -> Result<Option<String>> {
    let names = representative_names(schema, [derived, base]);
    let start = (derived.start(), base.start());
    let mut seen = HashSet::from([start.clone()]);
    let mut pending = VecDeque::from([start]);
    // Latest states of `derived` by state of `base`.
    let mut recent: HashMap<State, VecDeque<State>> = HashMap::new();
    while let Some((d, b)) = pending.pop_front() {
        let similar = recent.entry(b.clone()).or_default();
        if similar.iter().any(|known| derived.covers(known, &d)) {
            continue;
        }
        similar.push_front(d.clone());
        similar.truncate(COMPARED);
        if derived.accepts(&d) && !base.accepts(&b) {
            let missing = base.expected(schema, &b).join(", ");
            return Ok(Some(format!("the base type requires more content ({missing})")));
        }
        charge(work, names.len())?;
        for name in &names {
            let Some((next_d, bound_d)) = derived.step(schema, &d, name, work)? else { continue };
            // Elements cannot have an abstract declaration.
            if matches!(bound_d, Attribution::Element(id) if schema.element(id).is_abstract) {
                continue;
            }
            let Some((next_b, bound_b)) = base.step(schema, &b, name, work)? else {
                return Ok(Some(format!("the base type does not allow {} here", shown(name))));
            };
            let problem = match (binding(schema, &bound_d, name), binding(schema, &bound_b, name)) {
                _ if subsumes.is_none() => None,
                (_, Binding::Keyword(Process::Skip)) => None,
                (Binding::Keyword(Process::Skip), _) => Some("skip wildcard".to_owned()),
                (_, Binding::Keyword(Process::Lax)) => None,
                (Binding::Keyword(Process::Lax), _) => Some("lax wildcard".to_owned()),
                (Binding::Keyword(Process::Strict), Binding::Keyword(Process::Strict)) => None,
                // Without a global declaration, the strict wildcard accepts
                // no such element.
                (_, Binding::Keyword(Process::Strict)) => Some("the base type needs a global declaration".to_owned()),
                (Binding::Keyword(Process::Strict), Binding::Declaration(_)) => Some("wildcard".to_owned()),
                (Binding::Declaration(x), Binding::Declaration(y)) => {
                    if x == y {
                        None
                    } else {
                        subsumes.and_then(|s| s(x, y))
                    }
                }
            };
            if let Some(problem) = problem {
                return Ok(Some(format!("{} is less constrained than in the base type: {problem}", shown(name))));
            }
            let next = (next_d, next_b);
            if seen.insert(next.clone()) {
                if seen.len() > MAX_STATES {
                    return Err(too_complex());
                }
                pending.push_back(next);
            }
        }
    }
    Ok(None)
}
