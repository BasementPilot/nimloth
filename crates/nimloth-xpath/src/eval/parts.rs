//! Values that are passed on while they are evaluated (ADR 0031): the items of
//! a sequence one by one, and those of the maps and arrays that constructors
//! make part by part, so that they are never in memory as a whole.

use std::cell::Cell;
use std::rc::Rc;

use nimloth_xdm::{AtomicValue, Error, Item, Result};

use super::joint::{Branch, Joining, weight};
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

/// The value of an entry of a map that waits for those before it.
struct Waiting {
    key: Option<AtomicValue>,
    items: Vec<Item>,
    /// How much more can wait, if the content can be read again.
    left: Option<usize>,
    gave_up: Rc<Cell<bool>>,
}

impl PartSink for Waiting {
    fn takes_parts(&self) -> bool {
        false
    }

    fn item(&mut self, item: Item) -> Result<()> {
        if let Some(left) = &mut self.left {
            match left.checked_sub(weight(&item)) {
                Some(less) => *left = less,
                None => {
                    self.gave_up.set(true);
                    self.items = Vec::new();
                    return Err(Error::dynamic_limit("the value of an entry is too large to wait"));
                }
            }
        }
        self.items.push(item);
        Ok(())
    }

    fn start_map(&mut self) -> Result<()> {
        Err(no_parts())
    }

    fn key(&mut self, _: &AtomicValue) -> Result<bool> {
        Err(no_parts())
    }

    fn start_array(&mut self, _: bool) -> Result<()> {
        Err(no_parts())
    }

    fn member(&mut self) -> Result<()> {
        Err(no_parts())
    }

    fn end(&mut self) -> Result<()> {
        Err(no_parts())
    }
}

fn no_parts() -> Error {
    Error::unsupported("a value that waits does not come in parts")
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
            IrKind::For { slot, input, body, lookup } => self
                .visit_input(lookup.as_deref(), input, focus, &mut |ev, item, _| {
                    ev.set_local(*slot, nimloth_xdm::Sequence::one(item));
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
        match entries {
            [first, others @ ..] if !others.is_empty() && self.may_read() => {
                self.pass_joined(first, others, focus, to)?;
            }
            _ => entries.iter().try_for_each(|entry| self.pass_entry(entry, focus, to))?,
        }
        to.pass(|s| s.end())
    }

    fn pass_entry(&mut self, (k, v): &(Ir, Ir), focus: Option<&Focus>, to: &mut Receiver<'_>) -> Result<()> {
        let key = self.entry_key(k, focus)?;
        start_entry(&key, k, to)?;
        self.pass_on(v, focus, to)?;
        to.pass(|s| s.end())
    }

    /// The entries of a map that may all need the same content of a streamed
    /// document. The first is passed on at once, and the others afterwards.
    #[inline(never)]
    fn pass_joined(
        &mut self,
        first: &(Ir, Ir),
        others: &[(Ir, Ir)],
        focus: Option<&Focus>,
        to: &mut Receiver<'_>,
    ) -> Result<()> {
        let (watch, guard, documents) = (self.watch(), self.guard, self.env.documents);
        let is_tight = move || guard.is_tight();
        let together = documents.together(&watch, &is_tight)?;
        let left = together.can_resume().then(|| documents.waiting_size());
        let waiting = |_| Waiting { key: None, items: Vec::new(), left, gave_up: Rc::default() };
        let mut waiting: Vec<Waiting> = others.iter().map(waiting).collect();
        let this = &*self;
        let mut branches = Vec::with_capacity(others.len() + 1);
        let at_once = |mut join: Joining<'_>| this.for_branch(join.lend()).pass_entry(first, focus, to);
        branches.push(Branch::new(at_once, None));
        for ((k, v), waiting) in others.iter().zip(&mut waiting) {
            let gave_up = left.map(|_| Rc::clone(&waiting.gave_up));
            let work = move |mut join: Joining<'_>| {
                let mut evaluator = this.for_branch(join.lend());
                waiting.key = Some(evaluator.entry_key(k, focus)?);
                evaluator.pass_on(v, focus, &mut Receiver { sink: &mut *waiting, error: None })
            };
            branches.push(Branch::new(work, gave_up));
        }
        together.run(&mut branches)?;
        drop(branches);
        let mut again = waiting.iter().filter(|w| w.gave_up.get()).count();
        for (entry, waiting) in others.iter().zip(waiting) {
            if waiting.gave_up.get() {
                again -= 1;
                together.again(again == 0)?;
                self.pass_entry(entry, focus, to)?;
            } else if let Some(key) = &waiting.key {
                start_entry(key, &entry.0, to)?;
                waiting.items.into_iter().try_for_each(|item| to.pass(|s| s.item(item)))?;
                to.pass(|s| s.end())?;
            }
        }
        Ok(())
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

fn start_entry(key: &AtomicValue, place: &Ir, to: &mut Receiver<'_>) -> Result<()> {
    match to.pass(|s| s.key(key))? {
        true => Ok(()),
        false => Err(super::function::duplicate_key(key).with_span(place.span)),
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
