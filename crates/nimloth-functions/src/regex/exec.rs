//! A backtracking matcher with an explicit stack. Without back-references
//! it memoizes visited (instruction, position) states, which bounds the
//! work by the program size times the input length.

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

/// Visited (instruction, position) states.
enum Memo<'a> {
    None,
    Dense(&'a mut [u64]),
    /// Bit pages by page number: states near each other share a page.
    Sparse(std::collections::HashMap<usize, Box<[u64; PAGE_WORDS]>>),
}

impl Memo<'_> {
    /// Marks a state; returns false if it was already visited.
    fn visit(&mut self, key: usize) -> bool {
        match self {
            Memo::None => true,
            Memo::Dense(bits) => {
                let (word, bit) = (key / 64, 1u64 << (key % 64));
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
                let page = pages.entry(key / (64 * PAGE_WORDS)).or_insert_with(|| Box::new([0; PAGE_WORDS]));
                let (word, bit) = (key / 64 % PAGE_WORDS, 1u64 << (key % 64));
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
    registers: Vec<usize>,
    counters: Vec<u32>,
    stack: Vec<Job>,
}

enum Job {
    Try(usize, usize),
    RestoreSlot(usize, usize),
    RestoreRegister(usize, usize),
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
        steps.take_block(8 + 2 * self.groups + self.program.registers + self.program.counters)?;
        let insts = &self.program.insts;
        let width = input.len() - start + 1;
        let memo_bits = insts.len().saturating_mul(width);
        let mut visited = if !self.memoize {
            Memo::None
        } else if memo_bits <= MAX_DENSE_BITS {
            dense.clear();
            dense.resize(memo_bits.div_ceil(64), 0);
            Memo::Dense(dense)
        } else {
            Memo::Sparse(std::collections::HashMap::new())
        };
        let Scratch { slots, registers, counters, stack, .. } = scratch;
        slots.clear();
        slots.resize(2 * self.groups + 2, NONE);
        registers.clear();
        registers.resize(self.program.registers, NONE);
        counters.clear();
        counters.resize(self.program.counters, 0);
        stack.clear();
        stack.push(Job::Try(0, start));
        while let Some(job) = stack.pop() {
            let (mut pc, mut pos) = match job {
                Job::Try(pc, pos) => (pc, pos),
                Job::RestoreSlot(s, v) => {
                    if let Some(slot) = slots.get_mut(s) {
                        *slot = v;
                    }
                    continue;
                }
                Job::RestoreRegister(r, v) => {
                    if let Some(reg) = registers.get_mut(r) {
                        *reg = v;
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
                if !visited.visit((pos - start) * insts.len() + pc) {
                    break;
                }
                let Some(inst) = insts.get(pc) else { break };
                match inst {
                    Inst::Set(set) => match input.get(pos) {
                        Some(c) if self.set_matches(*set, *c) => {
                            pc += 1;
                            pos += 1;
                        }
                        _ => break,
                    },
                    Inst::Dot => match input.get(pos) {
                        Some(c) if *c != '\n' && *c != '\r' => {
                            pc += 1;
                            pos += 1;
                        }
                        _ => break,
                    },
                    Inst::Any => {
                        if pos < input.len() {
                            pc += 1;
                            pos += 1;
                        } else {
                            break;
                        }
                    }
                    Inst::Split(a, b) => {
                        stack.push(Job::Try(*b, pos));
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
                    Inst::Mark(r) => {
                        let old = registers.get(*r).copied().unwrap_or(NONE);
                        stack.push(Job::RestoreRegister(*r, old));
                        if let Some(reg) = registers.get_mut(*r) {
                            *reg = pos;
                        }
                        pc += 1;
                    }
                    Inst::Check(r) => {
                        if registers.get(*r).copied() == Some(pos) {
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
                            stack.push(Job::Try(*exit, pos));
                            pc += 1;
                        } else {
                            stack.push(Job::Try(pc + 1, pos));
                            pc = *exit;
                        }
                    }
                    Inst::Increment { counter, register, min, head } => {
                        let k = counters.get(*counter).copied().unwrap_or(0);
                        let mut next = k.saturating_add(1);
                        if let Some(r) = register {
                            if registers.get(*r).copied() == Some(pos) {
                                // An iteration that consumed nothing: further
                                // empty iterations can only satisfy the minimum.
                                if k >= *min {
                                    break;
                                }
                                next = *min;
                            }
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
