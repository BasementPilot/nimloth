//! Values that are passed on while they are evaluated (ADR 0031): the items of
//! a sequence one by one, and those of the maps and arrays that constructors
//! make part by part, so that they are never in memory as a whole.

use pegnix_xdm::{AtomicValue, Error, Item, Result};

use super::{Evaluator, Focus};
use crate::compile::ir::{Ir, IrKind};

/// Receives a value in parts.
pub trait PartSink {
    /// Whether maps and arrays can come in parts where the next item goes.
    fn takes_parts(&self) -> bool;

    /// The next item.
    ///
    /// # Errors
    ///
    /// It cannot be taken.
    fn item(&mut self, item: Item) -> Result<()>;

    /// A map starts, as the next item.
    ///
    /// # Errors
    ///
    /// It cannot be taken.
    fn start_map(&mut self) -> Result<()>;

    /// A key of the open map. Its value follows, up to [`PartSink::end`]. Returns
    /// `false` if the map has this key.
    ///
    /// # Errors
    ///
    /// It cannot be taken.
    fn key(&mut self, key: &AtomicValue) -> Result<bool>;

    /// An array starts, as the next item. Every item that follows is a
    /// member, or with `sequences` what is between [`PartSink::member`] and
    /// [`PartSink::end`].
    ///
    /// # Errors
    ///
    /// It cannot be taken.
    fn start_array(&mut self, sequences: bool) -> Result<()>;

    /// A member of an array of sequences starts.
    ///
    /// # Errors
    ///
    /// It cannot be taken.
    fn member(&mut self) -> Result<()>;

    /// What was started last ends.
    ///
    /// # Errors
    ///
    /// It cannot be taken.
    fn end(&mut self) -> Result<()>;
}

/// Passes on parts and keeps the error of the receiver apart, because it is not
/// one of the expression.
pub(crate) struct Receiver<'s> {
    pub sink: &'s mut dyn PartSink,
    pub error: Option<Error>,
}

impl Receiver<'_> {
    /// `Err` ends the evaluation; the caller looks at `error` first.
    fn pass<T>(&mut self, part: impl FnOnce(&mut dyn PartSink) -> Result<T>) -> Result<T> {
        part(self.sink).inspect_err(|e| self.error = Some(e.clone()))
    }
}

impl<'a> Evaluator<'a> {
    /// Evaluates an expression and passes on its value in parts.
    pub(crate) fn pass_on(&mut self, ir: &Ir, focus: Option<&Focus>, to: &mut Receiver<'_>) -> Result<()> {
        if !to.sink.takes_parts() || !constructs(ir) {
            return self.visit_items(ir, focus, &mut |_, item| to.pass(|s| s.item(item)).map(|()| false)).map(|_| ());
        }
        self.enter(ir)?;
        let result = self.env.budget.spend(1).and_then(|()| self.pass_parts(ir, focus, to));
        self.depth -= 1;
        result.map_err(|e| e.with_span(ir.span))
    }

    fn pass_parts(&mut self, ir: &Ir, focus: Option<&Focus>, to: &mut Receiver<'_>) -> Result<()> {
        match &ir.kind {
            IrKind::Sequence(parts) => parts.iter().try_for_each(|part| self.pass_on(part, focus, to)),
            IrKind::For { slot, input, body } => self
                .visit_items(input, focus, &mut |ev, item| {
                    ev.set_local(*slot, pegnix_xdm::Sequence::one(item));
                    ev.pass_on(body, focus, to).map(|()| false)
                })
                .map(|_| ()),
            IrKind::Let { slot, value, body } => {
                let value = self.eval(value, focus)?;
                self.set_local(*slot, value);
                self.pass_on(body, focus, to)
            }
            IrKind::If { condition, then_branch, else_branch } => {
                let branch = if self.ebv(condition, focus)? { then_branch } else { else_branch };
                self.pass_on(branch, focus, to)
            }
            IrKind::SimpleMap { lhs, rhs } => {
                let sized = self.needs_size(rhs);
                self.visit_focused(lhs, focus, sized, &mut |ev, f| ev.pass_on(rhs, Some(&f), to).map(|()| false))
                    .map(|_| ())
            }
            IrKind::MapConstructor(entries) => self.pass_map(entries, focus, to),
            IrKind::ArrayConstructor { square, members } => self.pass_array(*square, members, focus, to),
            _ => Ok(()),
        }
    }

    #[inline(never)]
    fn pass_map(&mut self, entries: &[(Ir, Ir)], focus: Option<&Focus>, to: &mut Receiver<'_>) -> Result<()> {
        to.pass(|s| s.start_map())?;
        // The entries may need the same content of a streamed document.
        let mut branches = self.env.documents.branches(entries.len())?;
        for (k, v) in entries {
            branches.next(&mut self.watch())?;
            let key = self.eval(k, focus)?;
            let key = self.single_key(&key)?;
            if !to.pass(|s| s.key(&key))? {
                return Err(super::function::duplicate_key(&key).with_span(k.span));
            }
            self.pass_on(v, focus, to)?;
            to.pass(|s| s.end())?;
        }
        to.pass(|s| s.end())
    }

    #[inline(never)]
    fn pass_array(&mut self, square: bool, members: &[Ir], focus: Option<&Focus>, to: &mut Receiver<'_>) -> Result<()> {
        to.pass(|s| s.start_array(square))?;
        for member in members {
            if square {
                to.pass(|s| s.member())?;
            }
            self.pass_on(member, focus, to)?;
            if square {
                to.pass(|s| s.end())?;
            }
        }
        to.pass(|s| s.end())
    }
}

/// Whether the value of an expression may come from a constructor of maps or
/// arrays, without anything that needs all of it.
fn constructs(ir: &Ir) -> bool {
    let mut open = vec![ir];
    while let Some(ir) = open.pop() {
        match &ir.kind {
            IrKind::MapConstructor(_) | IrKind::ArrayConstructor { .. } => return true,
            IrKind::Sequence(parts) => open.extend(parts),
            IrKind::For { body, .. } | IrKind::Let { body, .. } => open.push(body),
            IrKind::If { then_branch, else_branch, .. } => open.extend([&**then_branch, &**else_branch]),
            IrKind::SimpleMap { rhs, .. } => open.push(rhs),
            _ => {}
        }
    }
    false
}
