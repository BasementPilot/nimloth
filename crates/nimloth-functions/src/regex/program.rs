//! Compiling a parsed regular expression to a program for the
//! backtracking machine in `exec.rs`.

use std::collections::HashMap;

use nimloth_xdm::{Error, Result};

use super::charset::CharSet;
use super::parse::Node;

/// Maximum number of instructions (bounded repetitions are expanded).
const MAX_PROGRAM: usize = 1 << 20;
/// Repetition bounds above which a counted loop is used.
const COUNTED_THRESHOLD: u32 = 32;

#[derive(Debug)]
pub(crate) enum Inst {
    /// Matches one character in the set.
    Set(usize),
    /// Matches any character except `\n` and `\r`.
    Dot,
    /// Matches any character.
    Any,
    /// Tries the first target, then the second on backtracking.
    Split(usize, usize),
    Jmp(usize),
    /// Records the position in a capture slot.
    Save(usize),
    /// Records the position in a progress register.
    Mark(usize),
    /// Fails if the position equals the progress register (an iteration
    /// of an unbounded loop that consumed nothing).
    Check(usize),
    Start,
    End,
    LineStart,
    LineEnd,
    Backref(usize),
    /// Resets a repetition counter.
    CountInit(usize),
    /// The head of a counted loop: enters the body while the counter is
    /// below `min`, leaves at `max`, and otherwise tries both.
    Loop {
        counter: usize,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        exit: usize,
    },
    /// The end of a counted loop body: increments the counter (rejecting
    /// empty iterations beyond the minimum) and jumps back to `head`.
    Increment {
        counter: usize,
        register: Option<usize>,
        min: u32,
        head: usize,
    },
    Match,
}

pub(crate) struct Program {
    pub(crate) insts: Vec<Inst>,
    pub(crate) sets: Vec<CharSet>,
    pub(crate) registers: usize,
    pub(crate) counters: usize,
}

impl Program {
    /// The sets of an expression that is nothing but characters one after the other, such as `, ` or `[0-9]`.
    pub(crate) fn plain_sets(&self) -> Option<Vec<usize>> {
        let [Inst::Split(3, 1), Inst::Any, Inst::Jmp(0), Inst::Save(0), middle @ .., Inst::Save(1), Inst::Match] =
            &self.insts[..]
        else {
            return None;
        };
        let sets = middle.iter().map(|inst| if let Inst::Set(set) = inst { Some(*set) } else { None });
        sets.collect::<Option<Vec<_>>>().filter(|sets| !sets.is_empty())
    }
}

pub(crate) struct Options {
    pub(crate) dot_all: bool,
    pub(crate) multiline: bool,
}

pub(crate) fn compile(root: &Node, options: &Options) -> Result<Program> {
    let mut c = Compiler {
        prog: Program { insts: Vec::new(), sets: Vec::new(), registers: 0, counters: 0 },
        options,
        places: HashMap::new(),
    };
    // An unanchored search: a reluctant `.*` prefix.
    c.push(Inst::Split(3, 1))?;
    c.push(Inst::Any)?;
    c.push(Inst::Jmp(0))?;
    c.push(Inst::Save(0))?;
    c.node(root)?;
    c.push(Inst::Save(1))?;
    c.push(Inst::Match)?;
    Ok(c.prog)
}

struct Compiler<'a> {
    prog: Program,
    options: &'a Options,
    /// Where the sets of nodes are, by address: the copies of a repeated node share them.
    places: HashMap<*const CharSet, usize>,
}

impl Compiler<'_> {
    fn push(&mut self, inst: Inst) -> Result<usize> {
        if self.prog.insts.len() >= MAX_PROGRAM {
            return Err(Error::dynamic_limit("regular expression is too large"));
        }
        self.prog.insts.push(inst);
        Ok(self.prog.insts.len() - 1)
    }

    fn pc(&self) -> usize {
        self.prog.insts.len()
    }

    fn patch(&mut self, at: usize, inst: Inst) {
        if let Some(slot) = self.prog.insts.get_mut(at) {
            *slot = inst;
        }
    }

    fn node(&mut self, node: &Node) -> Result<()> {
        match node {
            Node::Empty => {}
            Node::Set(set) => {
                let sets = &mut self.prog.sets;
                let place = *self.places.entry(std::ptr::from_ref(set)).or_insert_with(|| {
                    sets.push(set.clone());
                    sets.len() - 1
                });
                self.push(Inst::Set(place))?;
            }
            Node::Dot => {
                self.push(if self.options.dot_all { Inst::Any } else { Inst::Dot })?;
            }
            Node::Start => {
                self.push(if self.options.multiline { Inst::LineStart } else { Inst::Start })?;
            }
            Node::End => {
                self.push(if self.options.multiline { Inst::LineEnd } else { Inst::End })?;
            }
            Node::Group(inner, capture) => match capture {
                Some(g) => {
                    self.push(Inst::Save(2 * g))?;
                    self.node(inner)?;
                    self.push(Inst::Save(2 * g + 1))?;
                }
                None => self.node(inner)?,
            },
            Node::Concat(items) => {
                for item in items {
                    self.node(item)?;
                }
            }
            Node::Alt(branches) => {
                let mut jumps = Vec::new();
                for (i, branch) in branches.iter().enumerate() {
                    if i + 1 < branches.len() {
                        let split = self.push(Inst::Split(0, 0))?;
                        self.node(branch)?;
                        jumps.push(self.push(Inst::Jmp(0))?);
                        let next = self.pc();
                        self.patch(split, Inst::Split(split + 1, next));
                    } else {
                        self.node(branch)?;
                    }
                }
                let end = self.pc();
                for j in jumps {
                    self.patch(j, Inst::Jmp(end));
                }
            }
            Node::Repeat { node, min, max, greedy } => self.repeat(node, *min, *max, *greedy)?,
            Node::Backref(g) => {
                self.push(Inst::Backref(*g))?;
            }
        }
        Ok(())
    }

    fn counted(&mut self, node: &Node, min: u32, max: Option<u32>, greedy: bool) -> Result<()> {
        let counter = self.prog.counters;
        self.prog.counters += 1;
        self.push(Inst::CountInit(counter))?;
        let head = self.push(Inst::Jmp(0))?;
        let register = if node.nullable() {
            self.prog.registers += 1;
            self.push(Inst::Mark(self.prog.registers - 1))?;
            Some(self.prog.registers - 1)
        } else {
            None
        };
        self.node(node)?;
        self.push(Inst::Increment { counter, register, min, head })?;
        let exit = self.pc();
        self.patch(head, Inst::Loop { counter, min, max, greedy, exit });
        Ok(())
    }

    fn split(&self, body: usize, exit: usize, greedy: bool) -> Inst {
        if greedy { Inst::Split(body, exit) } else { Inst::Split(exit, body) }
    }

    fn repeat(&mut self, node: &Node, min: u32, max: Option<u32>, greedy: bool) -> Result<()> {
        // Large bounds use a counter instead of copies of the body.
        if min > COUNTED_THRESHOLD || max.is_some_and(|m| m > COUNTED_THRESHOLD) {
            return self.counted(node, min, max, greedy);
        }
        for _ in 0..min {
            let before = self.pc();
            self.node(node)?;
            if self.pc() == before {
                // Nothing, any number of times. Nested ones would multiply the work.
                break;
            }
            if self.pc() >= MAX_PROGRAM {
                return Err(Error::dynamic_limit("regular expression is too large"));
            }
        }
        match max {
            Some(max) => {
                // Nested optional copies: (x(x(x)?)?)?
                let mut splits = Vec::new();
                for _ in min..max {
                    splits.push(self.push(Inst::Split(0, 0))?);
                    self.node(node)?;
                }
                let end = self.pc();
                for s in splits {
                    let inst = self.split(s + 1, end, greedy);
                    self.patch(s, inst);
                }
            }
            None => {
                let nullable = node.nullable();
                let split = self.push(Inst::Split(0, 0))?;
                let register = self.prog.registers;
                if nullable {
                    self.prog.registers += 1;
                    self.push(Inst::Mark(register))?;
                }
                self.node(node)?;
                if nullable {
                    self.push(Inst::Check(register))?;
                }
                self.push(Inst::Jmp(split))?;
                let end = self.pc();
                let inst = self.split(split + 1, end, greedy);
                self.patch(split, inst);
            }
        }
        Ok(())
    }
}
