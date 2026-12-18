//! `xsl:fork` (§18.1) and maps whose entries read the same document (ADR 0031):
//! the document is read once for all branches.
//!
//! The first branch writes its result where it belongs. Those of the others
//! wait until it is complete. If such a result becomes too large for the memory,
//! and the document can be read again, its branch gives up, and is executed on its
//! own later, when it can write as well.

use std::cell::Cell;
use std::rc::Rc;

use nimloth_xdm::node::construct::{TreePart, TreeSink};
use nimloth_xdm::{Error, Item, QName, Result, Sequence};
use nimloth_xpath::{Branch, Joining, weight};

use super::tree::Out;
use super::{Cx, Frame, Runtime};
use crate::ir::Instr;

/// Measures what waits of the result of a branch.
pub(crate) struct Meter {
    /// How much can wait, as a number of nodes, and how much waits.
    limit: usize,
    size: Cell<usize>,
    gave_up: Rc<Cell<bool>>,
    /// Whether the branch did something that cannot be done twice.
    is_bound: Cell<bool>,
    /// That of the branch around it.
    around: Option<Rc<Meter>>,
}

impl Meter {
    fn add(&self, size: usize) -> Result<()> {
        self.size.set(self.size.get().saturating_add(size));
        if self.size.get() > self.limit && !self.is_bound.get() {
            return self.give_up();
        }
        Ok(())
    }

    fn give_up(&self) -> Result<()> {
        self.gave_up.set(true);
        Err(Error::dynamic_limit("the result of a branch of xsl:fork is too large to wait"))
    }

    /// The branch must not be executed again.
    pub fn bind(&self) {
        self.is_bound.set(true);
        let mut around = self.around.as_ref();
        while let Some(meter) = around {
            meter.is_bound.set(true);
            around = meter.around.as_ref();
        }
    }
}

/// Items that wait until it is their turn.
pub(crate) struct Held {
    pub items: Vec<Item>,
    meter: Rc<Meter>,
}

impl Held {
    pub fn push(&mut self, item: Item) -> Result<()> {
        let size = weight(&item);
        self.items.push(item);
        self.meter.add(size)
    }

    /// For a tree that becomes one of the items.
    pub fn meter(&self) -> (Box<dyn TreeSink>, usize) {
        (Box::new(TooLarge(Rc::clone(&self.meter))), self.meter.limit)
    }
}

/// The place where a tree goes that is too large to wait: nowhere.
struct TooLarge(Rc<Meter>);

impl TreeSink for TooLarge {
    fn accepts(&mut self, _: Option<(&QName, bool)>) -> Option<bool> {
        Some(!self.0.is_bound.get())
    }

    fn divides_text(&self) -> bool {
        true
    }

    fn write(&mut self, _: &TreePart) -> Result<()> {
        self.0.give_up()
    }

    fn finish(&mut self) -> Result<()> {
        Ok(())
    }
}

/// A branch whose result waits.
struct Later {
    slots: Vec<Sequence>,
    out: Out,
    meter: Option<Rc<Meter>>,
}

impl Later {
    fn gave_up(&self) -> bool {
        self.meter.as_ref().is_some_and(|m| m.gave_up.get())
    }
}

/// How much of the results of branches can wait in memory, as a number of nodes.
pub(super) fn waiting_size(remembered: usize) -> usize {
    (remembered / 64).max(1)
}

impl Runtime {
    /// Instructions that may all need the same content of a streamed document.
    #[inline(never)]
    pub(super) fn fork(self: &Rc<Self>, body: &[Instr], cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let is_branch = |part: &&[Instr]| part.iter().any(|i| !matches!(i, Instr::At(_)));
        let parts: Vec<&[Instr]> = body.split_inclusive(|i| !matches!(i, Instr::At(_))).filter(is_branch).collect();
        match parts.as_slice() {
            [first, others @ ..] if !others.is_empty() && self.may_read() => {
                self.fork_reading(first, others, cx, frame, out)
            }
            _ => self.exec(body, cx, frame, out).map(|_| ()),
        }
    }

    #[inline(never)]
    fn fork_reading(
        self: &Rc<Self>,
        first: &[Instr],
        others: &[&[Instr]],
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let watch = |node: &_, left| self.watched(node, left);
        let guard = self.xpath.guard;
        let is_tight = move || guard.is_tight();
        let together = self.xpath.documents.together(&watch, &is_tight)?;
        let around = self.branch.borrow().clone();
        let measured = out.is_passed_on() && together.can_resume();
        let mut later: Vec<Later> = Vec::with_capacity(others.len());
        for _ in others {
            let meter = measured.then(|| {
                Rc::new(Meter {
                    limit: waiting_size(self.remembered),
                    size: Cell::new(0),
                    gave_up: Rc::default(),
                    is_bound: Cell::new(false),
                    around: around.clone(),
                })
            });
            let held = |meter: &Rc<Meter>| Out::Held(Held { items: Vec::new(), meter: Rc::clone(meter) });
            let out = meter.as_ref().map_or_else(Out::items, held);
            later.push(Later { slots: frame.to_vec(), out, meter });
        }
        let mut slots = frame.to_vec();
        let mut branches = Vec::with_capacity(others.len() + 1);
        let at_once = |mut join: Joining<'_>| {
            let mut frame = Frame::new(&mut slots, join.lend());
            self.exec(first, cx, &mut frame, out).map(|_| ())
        };
        branches.push(Branch::new(at_once, None));
        for (part, later) in others.iter().zip(&mut later) {
            let Later { slots, out, meter } = later;
            let gave_up = meter.as_ref().map(|m| Rc::clone(&m.gave_up));
            let work = move |mut join: Joining<'_>| {
                let mut frame = Frame::new(slots, join.lend());
                let around = self.branch.borrow().clone();
                let around = self.branch.replace(meter.clone().or(around));
                let result = self.exec(part, cx, &mut frame, out);
                self.branch.replace(around);
                result.map(|_| ())
            };
            branches.push(Branch::new(work, gave_up));
        }
        let result = together.run(&mut branches);
        drop(branches);
        result?;
        let mut again = later.iter().filter(|l| l.gave_up()).count();
        for (part, later) in others.iter().zip(later) {
            if later.gave_up() {
                drop(later);
                again -= 1;
                together.again(again == 0)?;
                let mut slots = frame.to_vec();
                self.exec(part, cx, &mut Frame::new(&mut slots, Joining::alone()), out)?;
            } else {
                out.sequence(&later.out.finish()?, self.budget())?;
            }
        }
        Ok(())
    }

    /// Something happens that must not happen twice.
    pub(crate) fn bind_branch(&self) {
        if let Some(meter) = &*self.branch.borrow() {
            meter.bind();
        }
    }
}
