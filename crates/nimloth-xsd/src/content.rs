//! Content models (XSD 1.1 Part 1 §3.4.4, §3.8, §3.9).
//!
//! A particle is compiled to a small program. The state of a match is the
//! set of elements and wildcards that can match the next child, each with
//! the values of the occurrence counters. Loops that do not need to count
//! (`?`, `*`, `+`) have no counter, so models without other occurrence
//! bounds run as precomputed finite automata.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use nimloth_xdm::{Error, QName, Result};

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
#[derive(Clone, Debug, Default)]
pub(crate) struct Positions {
    /// (program counter of a leaf, counters), sorted.
    configurations: Vec<(u32, Counters)>,
    accepts: bool,
    /// Which index they have, if they are tabulated. It is not a part of the value.
    index: Option<usize>,
}

impl PartialEq for Positions {
    fn eq(&self, other: &Self) -> bool {
        self.accepts == other.accepts && self.configurations == other.configurations
    }
}

impl Eq for Positions {}

impl std::hash::Hash for Positions {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.configurations.hash(state);
        self.accepts.hash(state);
    }
}

/// The size of a choice that gets an index.
const MIN_INDEXED: usize = 16;
/// How often it is searched before that.
const SEARCHED: u32 = 16;
/// The largest number of names in an index.
const MAX_INDEXED: usize = 100_000;

/// The positions of elements by name, for those that are used often.
#[derive(Debug, Default)]
struct ByName {
    uses: AtomicU32,
    /// The program counters. Names with several are not there.
    places: OnceLock<HashMap<QName, usize>>,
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
        indexes: Vec<ByName>,
        /// What it was made from.
        particle: Particle,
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
        let mut model = Model {
            leaves,
            body: Body::Program {
                code,
                minimums,
                start: Arc::default(),
                follow: Vec::new(),
                indexes: Vec::new(),
                particle: particle.clone(),
            },
            open,
        };
        model.prepare(work)?;
        Ok(Some(model))
    }

    /// Computes the start positions and, for models without counters, the
    /// positions after each leaf.
    fn prepare(&mut self, work: &mut usize) -> Result<()> {
        let Body::Program { code, minimums, .. } = &self.body else { return Ok(()) };
        let start = closure(code, minimums, [(0, vec![0; minimums.len()])], work)?;
        let (mut follow, mut tables) = (Vec::new(), 0);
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
                        // Whether it fits must not depend on the work that is
                        // left, or fewer steps could be enough for the same.
                        let mut rest = left;
                        let Ok(mut positions) = closure(code, minimums, [(next, Vec::new())], &mut rest) else {
                            // Too large to tabulate: computed on demand, which
                            // takes at least the steps of this attempt.
                            follow.clear();
                            break;
                        };
                        charge(work, left - rest)?;
                        left = rest;
                        positions.index = Some(known.len());
                        let positions = Arc::new(positions);
                        known.insert(next, Arc::clone(&positions));
                        positions
                    }
                };
                follow.push(positions);
            }
            tables = known.len();
        }
        if let Body::Program { start: s, follow: f, indexes, .. } = &mut self.body {
            *s = Arc::new(start);
            *f = follow;
            indexes.resize_with(tables, ByName::default);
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

    /// What the element declarations at tabulated positions say about a name, without a look at each of them.
    /// Nothing means that only that can tell.
    fn indexed(
        &self,
        (code, indexes): (&[Inst], &[ByName]),
        positions: &Positions,
        name: &QName,
    ) -> Option<(usize, ElementId)> {
        if positions.configurations.len() < MIN_INDEXED {
            return None;
        }
        let ByName { uses, places } = indexes.get(positions.index?)?;
        if places.get().is_none() && uses.fetch_add(1, Relaxed) < SEARCHED {
            return None;
        }
        let names = |pc: usize| match code.get(pc) {
            Some(Inst::Leaf(leaf)) => self.leaves.get(*leaf).map(|leaf| &*leaf.names),
            _ => None,
        };
        let places = places.get_or_init(|| {
            let all = || positions.configurations.iter().map(|(pc, _)| *pc as usize);
            if all().filter_map(names).map(HashMap::len).sum::<usize>() > MAX_INDEXED {
                return HashMap::new();
            }
            let mut found: HashMap<&QName, Option<usize>> = HashMap::new();
            for pc in all() {
                for name in names(pc).into_iter().flat_map(HashMap::keys) {
                    found.entry(name).and_modify(|place| *place = None).or_insert(Some(pc));
                }
            }
            found.into_iter().filter_map(|(name, pc)| Some((name.clone(), pc?))).collect()
        });
        let pc = *places.get(name)?;
        Some((pc, *names(pc)?.get(name)?))
    }

    fn advance(
        &self,
        schema: &Components,
        state: &State,
        name: &QName,
        work: &mut usize,
    ) -> Result<Option<(State, Attribution)>> {
        match (&self.body, state) {
            (Body::Program { code, minimums, follow, indexes, .. }, State::Sequence(positions)) => {
                charge(work, positions.configurations.len())?;
                let indexed = self.indexed((code, indexes), positions, name);
                if let Some((next, id)) = indexed.and_then(|(pc, id)| Some((follow.get(pc)?, id))) {
                    return Ok(Some((State::Sequence(Arc::clone(next)), Attribution::Element(id))));
                }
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
    let mut found = None;
    visit_rivals(&model, work, &mut |leaves, work| {
        found = model.conflict(leaves, work)?;
        Ok(found.is_none())
    })?;
    Ok(found)
}

/// Calls `visit` with the leaves that can match the next child, for every
/// state of the model, until it returns `false`.
fn visit_rivals(
    model: &Model,
    work: &mut usize,
    visit: &mut dyn FnMut(&[usize], &mut usize) -> Result<bool>,
) -> Result<()> {
    let Body::Program { code, minimums, follow, .. } = &model.body else {
        let all: Vec<usize> = (0..model.leaves.len()).collect();
        return visit(&all, work).map(drop);
    };
    let State::Sequence(start) = model.start() else { return Ok(()) };
    // Sets from the table are shared, so comparing addresses is enough.
    let mut tabulated: HashSet<*const Positions> = HashSet::new();
    let mut seen: HashSet<Arc<Positions>> = HashSet::from([Arc::clone(&start)]);
    // Without counters it only depends on the leaf what follows.
    let mut followed: HashSet<u32> = HashSet::new();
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
        if !visit(&leaves, work)? {
            return Ok(());
        }
        for (pc, list) in by_pc {
            if let Some(next) = follow.get(pc as usize) {
                if tabulated.insert(Arc::as_ptr(next)) {
                    pending.push(Arc::clone(next));
                }
                continue;
            }
            if minimums.is_empty() && !followed.insert(pc) {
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
    Ok(())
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

/// Says why an element that is bound to the first is less constrained than with the second.
fn less_constrained(bindings: (Binding, Binding), subsumes: &Subsumes<'_>) -> Option<String> {
    match bindings {
        (_, Binding::Keyword(Process::Skip)) => None,
        (Binding::Keyword(Process::Skip), _) => Some("skip wildcard".to_owned()),
        (_, Binding::Keyword(Process::Lax)) => None,
        (Binding::Keyword(Process::Lax), _) => Some("lax wildcard".to_owned()),
        (Binding::Keyword(Process::Strict), Binding::Keyword(Process::Strict)) => None,
        (Binding::Declaration(x), Binding::Keyword(Process::Strict)) => subsumes(x, None),
        (Binding::Keyword(Process::Strict), Binding::Declaration(_)) => Some("wildcard".to_owned()),
        (Binding::Declaration(x), Binding::Declaration(y)) if x == y => None,
        (Binding::Declaration(x), Binding::Declaration(y)) => subsumes(x, Some(y)),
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
    subsumes: Option<&Subsumes<'_>>,
    work: &mut usize,
) -> Result<Option<String>> {
    Ok(find_violation(schema, derived, base, subsumes, work)?.map(|v| v.problem))
}

/// Says what is wrong if the first declaration is not subsumed by the second,
/// or by a strict wildcard for a name without a global declaration.
type Subsumes<'a> = dyn Fn(ElementId, Option<ElementId>) -> Option<String> + 'a;

struct Violation {
    /// The child that is not allowed, unless children are missing.
    name: Option<QName>,
    problem: String,
}

fn find_violation(
    schema: &Components,
    derived: &Model,
    base: &Model,
    subsumes: Option<&Subsumes<'_>>,
    work: &mut usize,
) -> Result<Option<Violation>> {
    #[cfg(test)]
    let is_wanted = !tests::WITHOUT_SHORTCUT.get();
    #[cfg(not(test))]
    let is_wanted = true;
    if is_wanted {
        if let Some(found) = compare_all_groups(schema, derived, base, subsumes, work)? {
            #[cfg(test)]
            tests::DECIDED.set(tests::DECIDED.get() + 1);
            return Ok(found);
        }
    }
    let names = representative_names(schema, [derived, base]);
    let are_plain = is_wanted && derived.wildcards().chain(base.wildcards()).next().is_none();
    if are_plain && restricts_by_count(schema, derived, base, subsumes, work)? {
        #[cfg(test)]
        tests::DECIDED.set(tests::DECIDED.get() + 1);
        return Ok(None);
    }
    let start = (derived.start(), base.start());
    let mut seen = HashSet::from([start.clone()]);
    // Positions from the tables are shared, so their addresses are enough for most of them.
    let mut tabulated: HashSet<[*const Positions; 2]> = HashSet::new();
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
            let problem = format!("the base type requires more content ({missing})");
            return Ok(Some(Violation { name: None, problem }));
        }
        let choices = match are_plain {
            true => derived.choices(&d, work)?.zip(base.choices(&b, work)?),
            false => None,
        };
        if let Some((own, general)) = choices {
            #[cfg(test)]
            tests::DECIDED.set(tests::DECIDED.get() + 1);
            let mut own: Vec<_> = own.into_iter().filter(|(_, (id, _))| !schema.element(*id).is_abstract).collect();
            own.sort_by(|a, b| by_name(a.0, b.0));
            for (name, (id, next_d)) in own {
                let Some((other, next_b)) = general.get(name) else {
                    let problem = format!("the base type does not allow {} here", shown(name));
                    return Ok(Some(Violation { name: Some(name.clone()), problem }));
                };
                let bindings = (Binding::Declaration(id), Binding::Declaration(*other));
                if let Some(problem) = subsumes.and_then(|subsumes| less_constrained(bindings, subsumes)) {
                    let problem = format!("{} is less constrained than in the base type: {problem}", shown(name));
                    return Ok(Some(Violation { name: Some(name.clone()), problem }));
                }
                if tabulated.insert([Arc::as_ptr(next_d), Arc::as_ptr(next_b)]) {
                    let next = (State::Sequence(Arc::clone(next_d)), State::Sequence(Arc::clone(next_b)));
                    if seen.insert(next.clone()) {
                        pending.push_back(next);
                    }
                }
            }
            if seen.len() > MAX_STATES {
                return Err(too_complex());
            }
            continue;
        }
        charge(work, names.len())?;
        for name in &names {
            let Some((next_d, bound_d)) = derived.step(schema, &d, name, work)? else { continue };
            // Elements cannot have an abstract declaration.
            if matches!(bound_d, Attribution::Element(id) if schema.element(id).is_abstract) {
                continue;
            }
            let Some((next_b, bound_b)) = base.step(schema, &b, name, work)? else {
                let problem = format!("the base type does not allow {} here", shown(name));
                return Ok(Some(Violation { name: Some(name.clone()), problem }));
            };
            let bindings = (binding(schema, &bound_d, name), binding(schema, &bound_b, name));
            if let Some(problem) = subsumes.and_then(|subsumes| less_constrained(bindings, subsumes)) {
                let problem = format!("{} is less constrained than in the base type: {problem}", shown(name));
                return Ok(Some(Violation { name: Some(name.clone()), problem }));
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

/// The declaration for each name in a state, and what follows it.
type Choices<'m> = HashMap<&'m QName, (ElementId, &'m Arc<Positions>)>;

/// The size of a choice, and of an `all` group, for which a shortcut is worth it.
const MIN_SHORTENED: usize = if cfg!(test) { 1 } else { 8 };

impl Model {
    /// What can come next in a model without wildcards, as long as each name leads to one tabulated state.
    /// Nothing means that every name must be tried.
    fn choices(&self, state: &State, work: &mut usize) -> Result<Option<Choices<'_>>> {
        let (Body::Program { code, follow, .. }, State::Sequence(positions)) = (&self.body, state) else {
            return Ok(None);
        };
        if follow.is_empty() || positions.configurations.len() < MIN_SHORTENED {
            return Ok(None);
        }
        let mut choices = HashMap::new();
        for (pc, _) in &positions.configurations {
            let pc = *pc as usize;
            let (Some(Inst::Leaf(leaf)), Some(next)) = (code.get(pc), follow.get(pc)) else { return Ok(None) };
            let Some(leaf) = self.leaves.get(*leaf) else { return Ok(None) };
            charge(work, leaf.names.len() + 1)?;
            for (name, id) in leaf.names.iter() {
                if choices.insert(name, (*id, next)).is_some() {
                    return Ok(None);
                }
            }
        }
        Ok(Some(choices))
    }
}

/// How often elements for each member of an `all` group occur at least and at most. Others do not occur.
type Occurrences = HashMap<usize, (u64, Option<u64>)>;

/// Whether counting the elements is enough to know that `derived` is a restriction of an `all` group: its members do not
/// depend on each other. Trying all sequences can lead to every set of members. Both have no wildcards.
fn restricts_by_count(
    schema: &Components,
    derived: &Model,
    base: &Model,
    subsumes: Option<&Subsumes<'_>>,
    work: &mut usize,
) -> Result<bool> {
    let (Body::Program { particle, .. }, Body::All { members, .. }) = (&derived.body, &base.body) else {
        return Ok(false);
    };
    if members.len() < MIN_SHORTENED {
        return Ok(false);
    }
    let mut declared: HashMap<&QName, (usize, ElementId)> = HashMap::new();
    for (index, (leaf, ..)) in members.iter().enumerate() {
        let Some(leaf) = base.leaves.get(*leaf) else { return Ok(false) };
        charge(work, leaf.names.len() + 1)?;
        for (name, id) in leaf.names.iter() {
            if declared.insert(name, (index, *id)).is_some() {
                return Ok(false);
            }
        }
    }
    for leaf in &derived.leaves {
        charge(work, leaf.names.len() + 1)?;
        // Elements cannot have an abstract declaration.
        for (name, id) in leaf.names.iter().filter(|(_, id)| !schema.element(**id).is_abstract) {
            let Some((_, other)) = declared.get(name) else { return Ok(false) };
            let bindings = (Binding::Declaration(*id), Binding::Declaration(*other));
            if subsumes.and_then(|subsumes| less_constrained(bindings, subsumes)).is_some() {
                return Ok(false);
            }
        }
    }
    let counts = occurrences(schema, particle, &declared, work)?;
    Ok(members.iter().enumerate().all(|(index, (_, min, max))| {
        let (least, most) = counts.get(&index).copied().unwrap_or((0, Some(0)));
        least >= u64::from(*min) && max.is_none_or(|max| most.is_some_and(|most| most <= u64::from(max)))
    }))
}

fn occurrences(
    schema: &Components,
    particle: &Particle,
    declared: &HashMap<&QName, (usize, ElementId)>,
    work: &mut usize,
) -> Result<Occurrences> {
    let mut found = Occurrences::new();
    match &particle.term {
        _ if particle.max == Some(0) => return Ok(found),
        Term::Wildcard(_) => {}
        Term::Element(id) => {
            let names = schema.names_of(*id);
            charge(work, names.len() + 1)?;
            let names = names.iter().filter(|(_, id)| !schema.element(**id).is_abstract);
            found.extend(names.filter_map(|(name, _)| Some((declared.get(name)?.0, (1, Some(1))))));
            // Substitutes can belong to several members.
            if found.len() > 1 {
                found.values_mut().for_each(|(least, _)| *least = 0);
            }
        }
        Term::Sequence(items) | Term::All(items) => {
            for item in items.iter() {
                let counts = occurrences(schema, item, declared, work)?;
                charge(work, counts.len() + 1)?;
                for (member, (least, most)) in counts {
                    let sum = found.entry(member).or_insert((0, Some(0)));
                    *sum = (sum.0.saturating_add(least), sum.1.zip(most).map(|(a, b)| a.saturating_add(b)));
                }
            }
        }
        Term::Choice(items) => {
            let mut with: HashMap<usize, usize> = HashMap::new();
            for item in items.iter() {
                let counts = occurrences(schema, item, declared, work)?;
                charge(work, counts.len() + 1)?;
                for (member, (least, most)) in counts {
                    *with.entry(member).or_default() += 1;
                    let range = found.entry(member).or_insert((least, most));
                    *range = (range.0.min(least), range.1.zip(most).map(|(a, b)| a.max(b)));
                }
            }
            // The others have none of them.
            for (member, (least, _)) in &mut found {
                if with.get(member) != Some(&items.len()) {
                    *least = 0;
                }
            }
        }
    }
    for (least, most) in found.values_mut() {
        *least = least.saturating_mul(particle.min.into());
        *most = match (*most, particle.max) {
            (Some(0), _) => Some(0),
            (most, max) => most.zip(max).map(|(a, b)| a.saturating_mul(b.into())),
        };
    }
    Ok(found)
}

/// How long elements of a name are left to the member of an `all` group that has them.
struct Taken {
    most: Option<u32>,
    /// The member of the base type that has all of them, if it is one.
    only: Option<usize>,
}

/// What matches elements that no member of an `all` group declares.
struct Others<'m> {
    /// A wildcard that is a member, with its number.
    member: Option<(&'m Arc<Wildcard>, usize)>,
    open: Option<&'m Arc<Wildcard>>,
}

impl<'m> Others<'m> {
    /// `None` if it is not simple enough.
    fn of(model: &'m Model, members: &[(usize, u32, Option<u32>)]) -> Option<Self> {
        let mut found = members.iter().enumerate().filter_map(|(index, (leaf, _, max))| {
            let wildcard = model.leaves.get(*leaf)?.wildcard.as_ref()?;
            (*max != Some(0)).then_some((wildcard, index))
        });
        let member = found.next();
        let open = model.open.as_ref();
        (found.next().is_none() && open.is_none_or(|open| !open.suffix))
            .then(|| Self { member, open: open.map(|open| &open.wildcard) })
    }

    /// What matches elements with this name: the member comes first.
    fn for_name(
        &self,
        name: &QName,
        is_defined: impl Fn(&QName) -> bool,
    ) -> Option<(&'m Arc<Wildcard>, Option<usize>)> {
        let allows = |wildcard: &Wildcard| wildcard.allows(name, || is_defined(name));
        match self.member {
            Some((wildcard, index)) if allows(wildcard) => Some((wildcard, Some(index))),
            _ => self.open.filter(|open| allows(open)).map(|open| (open, None)),
        }
    }

    /// What matches everything that a wildcard does.
    fn for_wildcard(&self, wildcard: &Wildcard) -> Option<(&'m Arc<Wildcard>, Option<usize>)> {
        match self.member {
            Some((general, index)) if wildcard.is_subset(general) => Some((general, Some(index))),
            Some((general, _)) if wildcard.overlaps(general) => None,
            _ => self.open.filter(|open| wildcard.is_subset(open)).map(|open| (open, None)),
        }
    }
}

/// The same for two `all` groups, member by member: as the order does not matter, only
/// how often each element can occur counts, while there are as many states as sets of members.
/// `None` if that does not decide it. With wildcards it only tells that everything is as it should be.
fn compare_all_groups(
    schema: &Components,
    derived: &Model,
    base: &Model,
    subsumes: Option<&Subsumes<'_>>,
    work: &mut usize,
) -> Result<Option<Option<Violation>>> {
    let (Body::All { members: own, optional: may_be_empty }, Body::All { members: general, optional }) =
        (&derived.body, &base.body)
    else {
        return Ok(None);
    };
    let Some(others) = Others::of(base, general) else { return Ok(None) };
    let is_defined = |name: &QName| schema.is_global_element(name);
    // The member of the base type for each name.
    let mut declared: HashMap<&QName, (usize, ElementId)> = HashMap::new();
    // Names that a later member has as well, which takes over when the first cannot have more.
    let mut repeated: HashSet<&QName> = HashSet::new();
    for (index, (leaf, ..)) in general.iter().enumerate() {
        let Some(leaf) = base.leaves.get(*leaf) else { return Ok(None) };
        charge(work, leaf.names.len() + 1)?;
        for (name, id) in leaf.names.iter() {
            if declared.contains_key(name) {
                repeated.insert(name);
            } else {
                declared.insert(name, (index, *id));
            }
        }
    }
    // Otherwise something else could match what a member does not.
    let closed = base.wildcards().next().is_none() && !*optional && repeated.is_empty();
    let general_maximum = |member: usize| general.get(member).and_then(|(_, _, max)| *max);
    // How often elements for each member of the base type occur, with one of their names.
    let mut counts: Vec<(u32, Option<u32>, Option<&QName>)> = vec![(0, Some(0), None); general.len()];
    let mut known: HashSet<&QName> = HashSet::new();
    let mut needed = false;
    // The wildcards with how often they can match, and how long an element with some name is left to its member.
    let mut wildcards: Vec<(&Arc<Wildcard>, u32, Option<u32>)> = Vec::new();
    let mut taken: HashMap<&QName, Taken> = HashMap::new();
    for (leaf, min, max) in own.iter().filter(|(_, _, max)| *max != Some(0)) {
        let Some(leaf) = derived.leaves.get(*leaf) else { return Ok(None) };
        if let Some(wildcard) = &leaf.wildcard {
            wildcards.push((wildcard, *min, *max));
            needed |= *min > 0;
            continue;
        }
        charge(work, leaf.names.len() + 1)?;
        // Elements cannot have an abstract declaration.
        let mut names: Vec<_> = leaf.names.iter().filter(|(_, id)| !schema.element(**id).is_abstract).collect();
        names.sort_by(|a, b| by_name(a.0, b.0));
        if names.is_empty() && *min > 0 {
            return Ok(None);
        }
        needed |= *min > 0;
        let mut members: Vec<usize> = Vec::new();
        let mut elsewhere = false;
        for (name, id) in names {
            if !known.insert(name) {
                return Ok(None);
            }
            let Some((member, other)) = declared.get(name).copied() else {
                if !closed {
                    let Some((wildcard, member)) = others.for_name(name, is_defined) else { return Ok(None) };
                    let general = binding(schema, &Attribution::Wildcard(Arc::clone(wildcard)), name);
                    let bindings = (Binding::Declaration(*id), general);
                    if subsumes.and_then(|subsumes| less_constrained(bindings, subsumes)).is_some() {
                        return Ok(None);
                    }
                    match member {
                        Some(member) if !members.contains(&member) => {
                            members.push(member);
                            if let Some((_, most, _)) = counts.get_mut(member) {
                                *most = most.zip(*max).map(|(a, b)| a.saturating_add(b));
                            }
                        }
                        Some(_) => {}
                        None => elsewhere = true,
                    }
                    continue;
                }
                let problem = format!("the base type does not allow {} here", shown(name));
                return Ok(Some(Some(Violation { name: Some(name.clone()), problem })));
            };
            if let Some(problem) = subsumes.filter(|_| *id != other).and_then(|s| s(*id, Some(other))) {
                let problem = format!("{} is less constrained than in the base type: {problem}", shown(name));
                return Ok(Some(Some(Violation { name: Some(name.clone()), problem })));
            }
            if !members.contains(&member) {
                members.push(member);
                charge(work, members.len())?;
                if let Some((_, most, example)) = counts.get_mut(member) {
                    *most = most.zip(*max).map(|(a, b)| a.saturating_add(b));
                    example.get_or_insert(name);
                }
            }
        }
        let mut only = None;
        if let ([member], false) = (members.as_slice(), elsewhere) {
            only = Some(*member);
            if let Some((least, ..)) = counts.get_mut(*member) {
                *least = least.saturating_add(*min);
            }
        }
        taken.extend(leaf.names.keys().map(|name| (name, Taken { most: *max, only })));
    }
    if let Some(open) = &derived.open {
        if open.suffix {
            return Ok(None);
        }
        wildcards.push((&open.wildcard, 0, None));
    }
    for (wildcard, min, max) in wildcards {
        let Some((general, member)) = others.for_wildcard(wildcard) else { return Ok(None) };
        if subsumes.is_some() && general.process > wildcard.process {
            return Ok(None);
        }
        if let Some((least, most, _)) = member.and_then(|member| counts.get_mut(member)) {
            *least = least.saturating_add(min);
            *most = most.zip(max).map(|(a, b)| a.saturating_add(b));
        }
        // An element that the base type declares is only left to the wildcard when both types have as many as they can have.
        charge(work, declared.len())?;
        for (name, (member, _)) in &declared {
            if !wildcard.allows(name, || is_defined(name)) {
                continue;
            }
            let Some(Taken { most, only }) = taken.get(name) else { return Ok(None) };
            let allowed = general_maximum(*member);
            let together = *only == Some(*member) && allowed.is_some_and(|allowed| most.is_some_and(|m| m >= allowed));
            if most.is_some() && (!together || repeated.contains(name)) {
                return Ok(None);
            }
        }
    }
    // Without any element there is less than the members require. The base type has none either then, but not when one of
    // its members takes what comes from open content.
    let beside = derived.open.as_ref().and_then(|open| others.for_wildcard(&open.wildcard));
    let is_taken = beside.is_some_and(|(_, member)| member.is_some());
    let empty = *may_be_empty && needed && (!*optional || is_taken);
    let mut missing: Option<String> = None;
    for ((least, most, example), (leaf, min, max)) in counts.iter().zip(general) {
        if max.is_some_and(|max| most.is_none_or(|most| most > max)) {
            let Some(name) = example.filter(|_| closed) else { return Ok(None) };
            let problem = format!("the base type does not allow {} here", shown(name));
            return Ok(Some(Some(Violation { name: Some(name.clone()), problem })));
        }
        if *min > if empty { 0 } else { *least } {
            let names = base.leaves.get(*leaf).into_iter().flat_map(|leaf| leaf.names.keys());
            missing.get_or_insert(names.map(QName::readable).min().unwrap_or_default());
        }
    }
    Ok(match missing {
        None => Some(None),
        Some(_) if !closed => None,
        Some(name) => {
            let problem = format!("the base type requires more content ({name})");
            Some(Some(Violation { name: None, problem }))
        }
    })
}

/// Whether some extension of a type with the content `root` has a restriction
/// with the content `own` (clause 1.5 of Derivation Valid (Extension)).
/// Returns a description of what stands against it.
///
/// The best extension is built here. Its open content allows everything that
/// the rest does not match, which skip wildcards do without any condition.
/// After `root` comes again anything, but there the particles must be unique:
/// its first element can be matched
///
/// - by a wildcard for the namespaces of which `root` has no wildcard there;
/// - by a declaration, which takes precedence over the wildcards of `root`. That
///   is never worse than leaving the element to them, as everything may follow,
///   but such a declaration is not as general as a skip wildcard of `own`.
///
/// `same_type` says whether the type of the first declaration is a restriction
/// of that of the second, which must be the one for all particles of that name.
pub(crate) fn check_two_steps(
    schema: &Components,
    own: &Model,
    root: &ContentType,
    subsumes: &Subsumes<'_>,
    same_type: &dyn Fn(ElementId, ElementId) -> bool,
    work: &mut usize,
) -> Result<Option<String>> {
    let ContentType::Complex { particle, .. } = root else { return Ok(None) };
    let all = match &particle.term {
        Term::All(items) => Some(items),
        _ => None,
    };
    let rivals = Rivals::new(schema, particle, work)?;
    // The declarations of `root`, which those of the same name must agree with.
    let mut known: HashMap<QName, ElementId> = HashMap::new();
    let mut ids: HashSet<ElementId> = HashSet::new();
    particle.visit_terms(&mut |p| {
        if let Term::Element(id) = &p.term {
            ids.insert(*id);
            known.extend(schema.names_of(*id).iter().map(|(name, id)| (name.clone(), *id)));
        }
    });
    let mut first: Vec<(QName, ElementId)> = own.declared(schema, work)?;
    first.retain(|(name, id)| {
        rivals.wildcards.iter().any(|w| w.namespaces.allows(name.namespace()))
            && !rivals.names.contains(name)
            && !schema.element(*id).is_abstract
            && known.get(name).is_none_or(|r| r == id || same_type(*id, *r))
    });
    let subsumes = |specific: ElementId, general: Option<ElementId>| {
        let added = general.is_some_and(|g| !ids.contains(&g) && first.iter().any(|(_, id)| *id == g));
        if added { None } else { subsumes(specific, general) }
    };
    let attempt = |first: &[(QName, ElementId)], work: &mut usize| {
        let base = Model::extended(schema, particle, &rivals, first, work)?;
        find_violation(schema, own, &base, Some(&subsumes), work)
    };
    // A declaration that does not fit does not fit either if there are fewer
    // others, so it has to go.
    let mut chosen = first.clone();
    let violation = loop {
        let Some(violation) = attempt(&chosen, work)? else { return Ok(None) };
        let count = chosen.len();
        chosen.retain(|(name, _)| violation.name.as_ref() != Some(name));
        if chosen.len() == count {
            break violation;
        }
    };
    // In an `all` group, wildcards may need the elements that a declaration
    // takes away from them.
    let needs = |items: &Vec<Particle>| {
        particle.min == 0 || items.iter().any(|p| p.min > 0 && matches!(p.term, Term::Wildcard(_)))
    };
    if all.is_some_and(|items| needs(items)) {
        if first.len() > 16 {
            return Err(too_complex());
        }
        for mask in 0..(1u32 << first.len()) {
            let chosen: Vec<_> =
                first.iter().enumerate().filter(|(i, _)| mask >> i & 1 == 1).map(|(_, f)| f.clone()).collect();
            if attempt(&chosen, work)?.is_none() {
                return Ok(None);
            }
        }
    }
    Ok(Some(violation.problem))
}

/// What competes with particles that are added to a content model.
struct Rivals {
    names: HashSet<QName>,
    wildcards: Vec<Arc<Wildcard>>,
}

fn anything() -> Particle {
    Particle { min: 0, max: None, term: Term::Wildcard(Arc::new(Wildcard::any(Process::Skip))) }
}

impl Rivals {
    fn new(schema: &Components, root: &Particle, work: &mut usize) -> Result<Rivals> {
        let particle = match &root.term {
            Term::All(items) => {
                let items = items.iter().cloned().chain([anything()]).collect();
                Particle { term: Term::All(Arc::new(items)), ..root.clone() }
            }
            _ => Particle::once(Term::Sequence(Arc::new(vec![root.clone(), anything()]))),
        };
        let content = ContentType::Complex { mixed: false, particle, open: None };
        let mut rivals = Rivals { names: HashSet::new(), wildcards: Vec::new() };
        let Some(model) = Model::compile(schema, &content, true, work)? else { return Ok(rivals) };
        // What was added is the last leaf.
        let added = model.leaves.len().saturating_sub(1);
        let mut known = HashSet::new();
        visit_rivals(&model, work, &mut |leaves, work| {
            if leaves.contains(&added) {
                for i in leaves.iter().filter(|i| **i != added) {
                    let Some(leaf) = model.leaves.get(*i).filter(|_| known.insert(*i)) else { continue };
                    charge(work, leaf.names.len())?;
                    rivals.names.extend(leaf.names.keys().cloned());
                    rivals.wildcards.extend(leaf.wildcard.clone());
                }
            }
            Ok(true)
        })?;
        Ok(rivals)
    }
}

impl Model {
    /// The names for which the model has declarations, also those that its
    /// wildcards use.
    fn declared(&self, schema: &Components, work: &mut usize) -> Result<Vec<(QName, ElementId)>> {
        let mut out: HashMap<QName, ElementId> = HashMap::new();
        for leaf in &self.leaves {
            charge(work, leaf.names.len())?;
            out.extend(leaf.names.iter().map(|(name, id)| (name.clone(), *id)));
        }
        for w in self.wildcards().filter(|w| w.process != Process::Skip) {
            charge(work, schema.element_names.len())?;
            for (name, id) in schema.element_names.iter().filter(|(name, _)| w.allows(name, || true)) {
                out.entry(name.clone()).or_insert(*id);
            }
        }
        let mut out: Vec<_> = out.into_iter().collect();
        out.sort_by(|a, b| by_name(&a.0, &b.0));
        Ok(out)
    }

    /// The content `root` with what [`check_two_steps`] adds to it. `first`
    /// are the declarations.
    fn extended(
        schema: &Components,
        root: &Particle,
        rivals: &Rivals,
        first: &[(QName, ElementId)],
        work: &mut usize,
    ) -> Result<Model> {
        let declarations = first.iter().map(|(_, id)| Particle::once(Term::Element(*id)));
        let particle = match &root.term {
            Term::All(items) => {
                let declarations = declarations.map(|p| Particle { min: 0, max: None, ..p });
                Particle {
                    term: Term::All(Arc::new(items.iter().cloned().chain(declarations).collect())),
                    ..root.clone()
                }
            }
            _ => {
                let taken = rivals.wildcards.iter().map(|w| w.namespaces.clone()).reduce(|a, b| a.union(&b));
                let mut wildcard = Wildcard::any(Process::Skip);
                if let Some(taken) = taken {
                    wildcard.namespaces = taken.complement();
                }
                // The declarations are last, see below.
                let choice = [Particle::once(Term::Wildcard(Arc::new(wildcard)))].into_iter().chain(declarations);
                let choice = Particle::once(Term::Choice(Arc::new(choice.collect())));
                let added = Term::Sequence(Arc::new(vec![choice, anything()]));
                let added = Particle { min: 0, ..Particle::once(added) };
                Particle::once(Term::Sequence(Arc::new(vec![root.clone(), added])))
            }
        };
        let open = OpenContent { suffix: false, wildcard: Arc::new(Wildcard::any(Process::Skip)) };
        let content = ContentType::Complex { mixed: false, particle, open: Some(open) };
        let mut model = Self::new(schema, &content, work)?.ok_or_else(too_complex)?;
        // They are local ones: substitutes do not count.
        let after = usize::from(!matches!(root.term, Term::All(_)));
        let end = model.leaves.len().saturating_sub(after);
        let start = end.saturating_sub(first.len());
        for (leaf, (name, id)) in model.leaves[start..end].iter_mut().zip(first) {
            leaf.names = Arc::new(HashMap::from([(name.clone(), *id)]));
        }
        Ok(model)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    // Those here are `const`, which the lint does not see.
    #![allow(clippy::missing_const_for_thread_local)]

    use std::cell::Cell;

    thread_local! {
        /// Whether restrictions of `all` groups are checked like others.
        pub(super) static WITHOUT_SHORTCUT: Cell<bool> = const { Cell::new(false) };
        /// How often the comparison of members was enough.
        pub(super) static DECIDED: Cell<usize> = const { Cell::new(0) };
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 >> 33).unwrap() % n
        }

        fn one_in(&mut self, n: usize) -> bool {
            self.below(n) == 0
        }

        fn pick<'a>(&mut self, words: &[&'a str]) -> &'a str {
            words[self.below(words.len())]
        }

        fn wildcard(&mut self) -> String {
            let namespace =
                self.pick(&["##other", "##other", "##any", "##targetNamespace", "##local", "urn:o", "urn:o ##local"]);
            let except =
                self.pick(&["", "", "", " notQName='##defined'", " notQName='##definedSibling'", " notQName='t:g'"]);
            let process = self.pick(&["skip", "lax", "lax", "strict"]);
            format!("namespace='{namespace}'{except} processContents='{process}'")
        }

        fn occurs(&mut self) -> String {
            let min = self.pick(&["0", "0", "1"]);
            format!("minOccurs='{min}' maxOccurs='{}'", self.pick(&["1", "1", "2", "unbounded"]))
        }

        fn particle(&mut self) -> String {
            let kind =
                self.pick(&["name='a'", "name='b'", "name='c'", "ref='t:g'", "ref='t:s'", "ref='t:h'", "any", "any"]);
            let occurs = self.occurs();
            match kind {
                "any" => format!("<xs:any {} {occurs}/>", self.wildcard()),
                name if name.starts_with("ref") => format!("<xs:element {name} {occurs}/>"),
                name => {
                    format!("<xs:element {name} type='{}' {occurs}/>", self.pick(&["xs:int", "xs:int", "xs:integer"]))
                }
            }
        }

        /// The content of a type: open content, the group, and its particles.
        fn group(&mut self) -> (String, String, Vec<String>) {
            let mode = self.pick(&["interleave", "interleave", "suffix"]);
            let open = if self.one_in(3) {
                format!("<xs:openContent mode='{mode}'><xs:any {}/></xs:openContent>", self.wildcard())
            } else {
                String::new()
            };
            let min = if self.one_in(5) { "0" } else { "1" };
            let count = 1 + self.below(4);
            (open, format!("<xs:all minOccurs='{min}'>"), (0..count).map(|_| self.particle()).collect())
        }
    }

    fn text((open, all, particles): &(String, String, Vec<String>)) -> String {
        format!("{open}{all}{}</xs:all>", particles.concat())
    }

    impl Random {
        /// A group of elements and other groups.
        fn nested(&mut self, depth: usize) -> String {
            let count = self.below(5);
            let items = |random: &mut Self| {
                let item = |random: &mut Self| match depth > 0 && random.one_in(4) {
                    true => random.nested(depth - 1),
                    false => {
                        let name =
                            random.pick(&["name='a'", "name='b'", "name='c'", "ref='t:h'", "ref='t:g'", "ref='t:x'"]);
                        let ty = if name.starts_with("ref") {
                            ""
                        } else {
                            random.pick(&["type='xs:int'", "type='xs:int'", "type='xs:byte'"])
                        };
                        format!("<xs:element {name} {ty} {}/>", random.occurs())
                    }
                };
                (0..count).map(|_| item(random)).collect::<String>()
            };
            let group = self.pick(&["sequence", "sequence", "choice"]);
            let occurs = self.occurs();
            format!("<xs:{group} {occurs}>{}</xs:{group}>", items(self))
        }
    }

    /// Counting elements and going through the tables say the same as trying all names in all states.
    #[test]
    fn sequences_and_shortcuts() {
        let mut random = Random(0x2545_F491_4F6C_DD1D);
        let (mut good, mut bad) = (0, 0);
        let (rounds, least) = if cfg!(target_family = "wasm") { (2_000, 10) } else { (15_000, 100) };
        for _ in 0..rounds {
            let own = random.nested(2);
            let base = match random.below(3) {
                0 => {
                    let elements = [
                        "name='a' type='xs:int'",
                        "name='b' type='xs:int'",
                        "name='c' type='xs:int'",
                        "ref='t:g'",
                        "ref='t:h'",
                    ];
                    let kept = elements.iter().filter(|_| !random.one_in(6)).collect::<Vec<_>>();
                    let items: String =
                        kept.into_iter().map(|e| format!("<xs:element {e} {}/>", random.occurs())).collect();
                    format!("<xs:all minOccurs='{}'>{items}</xs:all>", random.pick(&["0", "1", "1"]))
                }
                1 => own.replacen("minOccurs='1'", "minOccurs='0'", 1 + random.below(3)),
                _ => random.nested(1),
            };
            let schema = format!(
                "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:t='urn:t' targetNamespace='urn:t'>\
                 <xs:element name='g' type='xs:int'/><xs:element name='s' type='xs:int' substitutionGroup='t:g'/><xs:element name='h' type='xs:int'/>\
                 <xs:element name='x' type='xs:int' abstract='true'/><xs:element name='y' type='xs:int' substitutionGroup='t:x t:h'/>\
                 <xs:complexType name='B'>{base}</xs:complexType><xs:complexType name='R'><xs:complexContent>\
                 <xs:restriction base='t:B'>{own}</xs:restriction></xs:complexContent></xs:complexType></xs:schema>"
            );
            let build = |without: bool| {
                WITHOUT_SHORTCUT.set(without);
                let built = crate::Schema::parse(&schema).map(|_| ());
                WITHOUT_SHORTCUT.set(false);
                built.map_err(|e| e.message().to_owned())
            };
            let decided = DECIDED.get();
            let quick = build(false);
            if DECIDED.get() > decided {
                assert_eq!(quick, build(true), "{schema}");
                if quick.is_ok() { good += 1 } else { bad += 1 }
            }
        }
        assert!(good > least && bad > least, "{good} {bad}");
    }

    /// The comparison of members says the same as trying all sequences.
    #[test]
    fn members_and_sequences() {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        let (mut good, mut bad) = (0, 0);
        for _ in 0..if cfg!(target_family = "wasm") { 1_000 } else { 5_000 } {
            let base = random.group();
            let mut own = base.clone();
            for _ in 0..random.below(3) {
                match random.below(6) {
                    0 => own.0 = random.group().0,
                    1 => own.1 = random.group().1,
                    2 if own.2.len() > 1 => drop(own.2.remove(random.below(own.2.len()))),
                    3 => own.2.push(random.particle()),
                    _ => {
                        let at = random.below(own.2.len());
                        own.2[at] = random.particle();
                    }
                }
            }
            let mut schema = format!(
                "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema' xmlns:t='urn:t' targetNamespace='urn:t'>\
                 <xs:element name='g' type='xs:int'/><xs:element name='s' type='xs:int' substitutionGroup='t:g'/><xs:element name='h' type='xs:int'/>\
                 <xs:complexType name='B'>{}</xs:complexType><xs:complexType name='R'><xs:complexContent>\
                 <xs:restriction base='t:B'>{}</xs:restriction></xs:complexContent></xs:complexType>",
                text(&base),
                text(&own)
            );
            if random.one_in(3) {
                schema.push_str(&format!(
                    "<xs:complexType name='E'><xs:complexContent><xs:extension base='t:R'><xs:all>{}</xs:all></xs:extension></xs:complexContent></xs:complexType>",
                    random.particle()
                ));
            }
            schema.push_str("</xs:schema>");
            let build = |without: bool| {
                WITHOUT_SHORTCUT.set(without);
                let built = crate::Schema::parse(&schema).map(|_| ());
                WITHOUT_SHORTCUT.set(false);
                built.map_err(|e| e.message().split(':').next().unwrap_or_default().to_owned())
            };
            let decided = DECIDED.get();
            let quick = build(false);
            if DECIDED.get() > decided {
                assert_eq!(quick, build(true), "{schema}");
                if quick.is_ok() { good += 1 } else { bad += 1 }
            }
        }
        assert!(good > 100 && bad > 10, "{good} {bad}");
    }
}
