//! A backtracking matcher with an explicit stack. Without back-references
//! it memoizes visited states, which bounds the work by the program size
//! times the input length.
//!
//! A state is everything that decides how the search goes on from there: the
//! instruction, the position, how many of the iterations around it are still empty, and
//! the counters of the loops around it. When an outer iteration is empty the inner ones are,
//! so that their number says which ones.

use std::collections::{HashMap, HashSet};

use nimloth_xdm::{Error, Result, WorkBudget};

use super::charset::are_case_variants;
use super::program::{Inst, Program};

/// Maximum number of steps spent on one input string, summed over all the
/// searches of `fn:replace`, `fn:tokenize` or `fn:analyze-string`.
const MAX_STEPS: u64 = 300_000_000;
/// Matcher steps that count as one step of the evaluation's budget.
const STEPS_PER_UNIT: u64 = 8;

/// Counts the steps spent on one input string.
pub(crate) struct Steps<'a> {
    left: u64,
    budget: &'a WorkBudget,
}

impl<'a> Steps<'a> {
    pub(crate) fn new(budget: &'a WorkBudget) -> Self {
        Self { left: MAX_STEPS, budget }
    }

    #[inline]
    fn take(&mut self) -> Result<()> {
        if self.left == 0 {
            return Err(Error::dynamic_limit("regular expression matching takes too many steps"));
        }
        self.left -= 1;
        if self.left % STEPS_PER_UNIT == 0 { self.budget.spend(1) } else { Ok(()) }
    }

    /// Takes `count` steps at once.
    pub(crate) fn take_many(&mut self, count: u64) -> Result<()> {
        let Some(left) = self.left.checked_sub(count) else {
            return Err(Error::dynamic_limit("regular expression matching takes too many steps"));
        };
        let units = self.left.div_ceil(STEPS_PER_UNIT) - left.div_ceil(STEPS_PER_UNIT);
        self.left = left;
        self.budget.spend(units)
    }

    /// Takes the steps for touching `count` characters or slots.
    pub(crate) fn take_block(&self, count: usize) -> Result<()> {
        self.budget.spend(count as u64 / STEPS_PER_UNIT)
    }
}

/// Largest dense memo (bits); larger searches use a sparse set, so the
/// cost of a search is proportional to the states it actually visits.
const MAX_DENSE_BITS: usize = 1 << 16;

/// Words per page of a sparse memo.
const PAGE_WORDS: usize = 32;

/// Steps per character and instruction before states with counters are remembered, which most
/// expressions do not need. Tests want to see what remembering does.
const STEPS_WITHOUT_MEMO: u64 = if cfg!(test) { 0 } else { 4 };
/// The largest number of states with counters that are remembered.
const MAX_COUNTED_STATES: usize = 1 << 20;

/// Visited states.
enum Memo<'a> {
    None,
    Dense(&'a mut [u64]),
    /// Bit pages by page number: states near each other share a page.
    Sparse(HashMap<u64, Box<[u64; PAGE_WORDS]>>),
    /// States with up to two counters, only of instructions that several ways lead to, once so many steps are taken.
    Counted {
        after: u64,
        seen: HashSet<(u64, [u32; 2])>,
    },
}

impl Memo<'_> {
    /// Marks a state; returns false if it was already visited. `counters` are those in use where several ways
    /// lead to.
    #[inline]
    fn visit(&mut self, key: u64, counters: impl FnOnce() -> Option<[u32; 2]>) -> bool {
        match self {
            Memo::None => true,
            Memo::Counted { after, seen } => {
                if *after > 0 {
                    *after -= 1;
                    return true;
                }
                match counters() {
                    Some(counters) if seen.len() < MAX_COUNTED_STATES => seen.insert((key, counters)),
                    Some(counters) => !seen.contains(&(key, counters)),
                    None => true,
                }
            }
            Memo::Dense(bits) => {
                let (word, bit) = ((key / 64) as usize, 1u64 << (key % 64));
                match bits.get_mut(word) {
                    Some(w) if *w & bit != 0 => false,
                    Some(w) => {
                        *w |= bit;
                        true
                    }
                    None => false,
                }
            }
            Memo::Sparse(pages) => {
                let page = pages.entry(key / (64 * PAGE_WORDS as u64)).or_insert_with(|| Box::new([0; PAGE_WORDS]));
                let (word, bit) = ((key / 64) as usize % PAGE_WORDS, 1u64 << (key % 64));
                let fresh = page[word] & bit == 0;
                page[word] |= bit;
                fresh
            }
        }
    }
}

/// The memory for searches, which those in one input share.
#[derive(Default)]
pub(crate) struct Scratch {
    visited: Vec<u64>,
    slots: Vec<usize>,
    counters: Vec<u32>,
    stack: Vec<Job>,
}

enum Job {
    /// Goes on at an instruction and a position, within so many empty iterations.
    Try(usize, usize, u32),
    RestoreSlot(usize, usize),
    RestoreCounter(usize, u32),
}

const NONE: usize = usize::MAX;

pub(crate) struct Machine<'a> {
    pub(crate) program: &'a Program,
    pub(crate) groups: usize,
    pub(crate) case_insensitive: bool,
    pub(crate) memoize: bool,
}

impl Machine<'_> {
    fn set_matches(&self, set: usize, c: char) -> bool {
        // Case-insensitive sets are closed under case mapping when compiled.
        self.program.sets.get(set).is_some_and(|s| s.contains(c))
    }

    /// The counters that decide how the search goes on from an instruction that several ways lead to.
    /// There is no answer for others, and with more than two.
    fn counters_at(&self, pc: usize, counters: &[u32]) -> Option<[u32; 2]> {
        let used = counters.get(..self.program.joins.get(pc).copied().flatten()?)?;
        match used {
            [] => Some([0, 0]),
            [a] => Some([*a, 0]),
            [a, b] => Some([*a, *b]),
            _ => None,
        }
    }

    fn chars_equal(&self, a: char, b: char) -> bool {
        a == b || (self.case_insensitive && are_case_variants(a, b))
    }

    /// Searches `input` from `start`; returns the capture slots of the
    /// leftmost match (`2 * groups + 2` positions, `None` when unset).
    pub(crate) fn search(
        &self,
        input: &[char],
        start: usize,
        steps: &mut Steps<'_>,
        scratch: &mut Scratch,
    ) -> Result<Option<Vec<Option<usize>>>> {
        let mut dense = std::mem::take(&mut scratch.visited);
        let result = self.search_with(input, start, steps, scratch, &mut dense);
        scratch.visited = dense;
        result
    }

    fn search_with(
        &self,
        input: &[char],
        start: usize,
        steps: &mut Steps<'_>,
        scratch: &mut Scratch,
        dense: &mut Vec<u64>,
    ) -> Result<Option<Vec<Option<usize>>>> {
        // Setting up the search.
        steps.take_block(8 + 2 * self.groups + self.program.loops)?;
        let insts = &self.program.insts;
        let width = input.len() - start + 1;
        // With 32-bit addresses, numbers of states can be larger than those.
        let stages = self.program.marks as u64 + 1;
        let states = (insts.len() as u64).saturating_mul(stages);
        let memo_bits = usize::try_from(states.saturating_mul(width as u64)).unwrap_or(usize::MAX);
        let mut visited = if !self.memoize {
            Memo::None
        } else if self.program.counters > 0 {
            let after = (insts.len() as u64).saturating_mul(width as u64).saturating_mul(STEPS_WITHOUT_MEMO);
            Memo::Counted { after, seen: HashSet::new() }
        } else if memo_bits <= MAX_DENSE_BITS {
            dense.clear();
            dense.resize(memo_bits.div_ceil(64), 0);
            Memo::Dense(dense)
        } else {
            Memo::Sparse(HashMap::new())
        };
        let Scratch { slots, counters, stack, .. } = scratch;
        slots.clear();
        slots.resize(2 * self.groups + 2, NONE);
        counters.clear();
        counters.resize(self.program.counters, 0);
        stack.clear();
        stack.push(Job::Try(0, start, 0));
        while let Some(job) = stack.pop() {
            let (mut pc, mut pos, mut empty) = match job {
                Job::Try(pc, pos, empty) => (pc, pos, empty),
                Job::RestoreSlot(s, v) => {
                    if let Some(slot) = slots.get_mut(s) {
                        *slot = v;
                    }
                    continue;
                }
                Job::RestoreCounter(c, v) => {
                    if let Some(counter) = counters.get_mut(c) {
                        *counter = v;
                    }
                    continue;
                }
            };
            loop {
                steps.take()?;
                let state = ((pos - start) as u64 * insts.len() as u64 + pc as u64) * stages + u64::from(empty);
                if !visited.visit(state, || self.counters_at(pc, counters)) {
                    break;
                }
                let Some(inst) = insts.get(pc) else { break };
                match inst {
                    Inst::Set(set) => match input.get(pos) {
                        Some(c) if self.set_matches(*set, *c) => {
                            pc += 1;
                            pos += 1;
                            empty = 0;
                        }
                        _ => break,
                    },
                    Inst::Dot => match input.get(pos) {
                        Some(c) if *c != '\n' && *c != '\r' => {
                            pc += 1;
                            pos += 1;
                            empty = 0;
                        }
                        _ => break,
                    },
                    Inst::Any => {
                        if pos < input.len() {
                            pc += 1;
                            pos += 1;
                            empty = 0;
                        } else {
                            break;
                        }
                    }
                    Inst::Split(a, b) => {
                        stack.push(Job::Try(*b, pos, empty));
                        pc = *a;
                    }
                    Inst::Jmp(a) => pc = *a,
                    Inst::Save(s) => {
                        let old = slots.get(*s).copied().unwrap_or(NONE);
                        stack.push(Job::RestoreSlot(*s, old));
                        if let Some(slot) = slots.get_mut(*s) {
                            *slot = pos;
                        }
                        pc += 1;
                    }
                    Inst::Mark => {
                        empty += 1;
                        pc += 1;
                    }
                    Inst::Check => {
                        if empty > 0 {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::Start => {
                        if pos != 0 {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::End => {
                        if pos != input.len() {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::LineStart => {
                        // After a newline, except one that ends the input.
                        if pos != 0 && (pos == input.len() || input.get(pos - 1) != Some(&'\n')) {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::LineEnd => {
                        // Before a newline, or at the end of an input that
                        // does not end with one (F&O §5.6.2).
                        let at_end = pos == input.len() && input.last() != Some(&'\n');
                        if !at_end && input.get(pos) != Some(&'\n') {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::Backref(g) => {
                        let (s, e) = (slots.get(2 * g).copied(), slots.get(2 * g + 1).copied());
                        match (s, e) {
                            (Some(s), Some(e)) if s != NONE && e != NONE && s <= e => {
                                let len = e - s;
                                steps.take_block(len)?;
                                let ok = input.get(pos..pos + len).is_some_and(|actual| {
                                    actual.iter().zip(&input[s..e]).all(|(a, b)| self.chars_equal(*a, *b))
                                });
                                if !ok {
                                    break;
                                }
                                pos += len;
                                if len > 0 {
                                    empty = 0;
                                }
                            }
                            // A group that has not matched matches the empty string.
                            _ => {}
                        }
                        pc += 1;
                    }
                    Inst::CountInit(c) => {
                        let old = counters.get(*c).copied().unwrap_or(0);
                        stack.push(Job::RestoreCounter(*c, old));
                        if let Some(counter) = counters.get_mut(*c) {
                            *counter = 0;
                        }
                        pc += 1;
                    }
                    Inst::Loop { counter, min, max, greedy, exit } => {
                        let k = counters.get(*counter).copied().unwrap_or(0);
                        if k < *min {
                            pc += 1;
                        } else if max.is_some_and(|m| k >= m) {
                            pc = *exit;
                        } else if *greedy {
                            stack.push(Job::Try(*exit, pos, empty));
                            pc += 1;
                        } else {
                            stack.push(Job::Try(pc + 1, pos, empty));
                            pc = *exit;
                        }
                    }
                    Inst::Increment { counter, marked, min, bounded, head } => {
                        let k = counters.get(*counter).copied().unwrap_or(0);
                        // Without a maximum, all numbers from the minimum on are the same.
                        let mut next = if *bounded { k.saturating_add(1) } else { k.saturating_add(1).min(*min) };
                        if *marked && empty > 0 {
                            // An iteration that consumed nothing: further
                            // empty iterations can only satisfy the minimum.
                            if k >= *min {
                                break;
                            }
                            // From here on every iteration fails that is not empty: this one was tried with all
                            // others before. At least as many as there are more iterations than characters
                            // must be empty; without them it is the same search with fewer iterations.
                            if self.memoize {
                                let characters = u32::try_from(input.len() - pos).unwrap_or(u32::MAX);
                                next = next.max(min.saturating_sub(characters));
                            }
                            empty -= 1;
                        }
                        stack.push(Job::RestoreCounter(*counter, k));
                        if let Some(c) = counters.get_mut(*counter) {
                            *c = next;
                        }
                        pc = *head;
                    }
                    Inst::Match => {
                        return Ok(Some(slots.iter().map(|s| if *s == NONE { None } else { Some(*s) }).collect()));
                    }
                }
            }
        }
        Ok(None)
    }
}
