//! Visiting the items of an expression one by one (ADR 0021).
//!
//! `some`, `every`, `fn:head`, `fn:exists`, `fn:empty` and predicates such as
//! `[1]` often need only the first items. Computing all the others first can
//! take any amount of time, and with ranges more memory than there is. §2.3.4
//! allows leaving out the rest, with the errors in it.

use nimloth_xdm::{Error, Item, Result, Sequence};

use super::index::Filtered;
use super::places::selection;
use super::range::integer;
use super::{Evaluator, Focus, path};
use crate::compile::infer::{reads_position, reads_size};
use crate::compile::ir::{Ir, IrKind, Lookup, StepKey};

/// What became of a visit of the input of a loop.
pub(super) struct VisitedInput {
    pub stopped: bool,
    /// Whether the input has no items at all.
    pub is_empty: bool,
}

/// Receives items in order, and returns whether that is enough.
type Stop<'s, 'a> = &'s mut dyn FnMut(&mut Evaluator<'a>, Item) -> Result<bool>;

/// Whether [`Evaluator::visit_items`] does better than evaluating all of it.
fn streams(ir: &Ir) -> bool {
    matches!(
        ir.unkept().kind,
        IrKind::Range(..)
            | IrKind::Sequence(_)
            | IrKind::For { .. }
            | IrKind::Let { .. }
            | IrKind::If { .. }
            | IrKind::SimpleMap { .. }
            | IrKind::Filter { .. }
    )
}

impl<'a> Evaluator<'a> {
    /// The first `limit` items of an expression, without evaluating the rest
    /// of it; `None` if it has to be evaluated as a whole.
    pub(super) fn first_items(&mut self, ir: &Ir, focus: Option<&Focus>, limit: usize) -> Result<Option<Vec<Item>>> {
        if limit == 0 {
            return Ok(None);
        }
        if let IrKind::Query(query) = &ir.kind {
            return self.first_kept(query, focus, limit);
        }
        if let Some(nodes) = self.first_nodes(ir, focus, limit)? {
            return Ok(Some(nodes));
        }
        if !streams(ir) && !self.reads(ir, focus)? {
            return Ok(None);
        }
        let mut out = Vec::new();
        self.visit_items(ir, focus, &mut |ev, item| {
            out.push(item);
            ev.check_length(out.len())?;
            Ok(out.len() >= limit)
        })?;
        Ok(Some(out))
    }

    /// Whether an expression yields an item; `None` as for
    /// [`Evaluator::first_items`].
    pub(super) fn nonempty(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<bool>> {
        let ir = if self.may_read() { ir.unkept() } else { ir };
        match self.nonempty_path(ir, focus)? {
            None if streams(ir) || self.reads(ir, focus)? => {
                self.visit_items(ir, focus, &mut |_, _| Ok(true)).map(Some)
            }
            known => Ok(known),
        }
    }

    /// Calls `stop` with the items of an expression until it returns true.
    /// Returns whether it did.
    pub(crate) fn visit_items(&mut self, ir: &Ir, focus: Option<&Focus>, stop: Stop<'_, 'a>) -> Result<bool> {
        // What is read is not kept.
        let ir = if self.may_read() { ir.unkept() } else { ir };
        self.enter(ir)?;
        let result = self.env.budget.spend(1).and_then(|()| self.visit_streamed(ir, focus, stop));
        self.depth -= 1;
        result.map_err(|e| e.with_span(ir.span))
    }

    pub(super) fn visit_streamed(&mut self, ir: &Ir, focus: Option<&Focus>, stop: Stop<'_, 'a>) -> Result<bool> {
        if let Some(stopped) = self.visit_reading(ir, focus, stop)? {
            return Ok(stopped);
        }
        match &ir.kind {
            IrKind::Range(..) => self.visit_focused(ir, focus, false, &mut |ev, f| stop(ev, f.item)),
            IrKind::Sequence(parts) => {
                for part in parts {
                    if self.visit_items(part, focus, stop)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            IrKind::For { slot, input, body, lookup } => {
                let visited = self.visit_input(lookup.as_deref(), input, focus, &mut |ev, item, _| {
                    ev.set_local(*slot, Sequence::one(item));
                    ev.visit_items(body, focus, stop)
                })?;
                Ok(visited.stopped)
            }
            IrKind::Let { slot, value, body } => {
                let value = self.eval(value, focus)?;
                self.set_local(*slot, value);
                self.visit_items(body, focus, stop)
            }
            IrKind::If { condition, then_branch, else_branch } => {
                let branch = if self.ebv(condition, focus)? { then_branch } else { else_branch };
                self.visit_items(branch, focus, stop)
            }
            IrKind::SimpleMap { lhs, rhs } => {
                self.visit_focused(lhs, focus, self.needs_size(rhs), &mut |ev, f| ev.visit_items(rhs, Some(&f), stop))
            }
            IrKind::Filter { base, predicate, key } if !path::selects_position(predicate) => {
                if let Some(stopped) = self.visit_selected(base, predicate, focus, stop)? {
                    return Ok(stopped);
                }
                match self.visit_keyed(base, predicate, key.as_ref(), focus, stop)? {
                    Some(stopped) => Ok(stopped),
                    None => self.visit_filtered(base, predicate, focus, stop),
                }
            }
            IrKind::Query(query) if streams(ir) => self.visit_kept(query, focus, stop),
            _ => {
                if let Some(stopped) = self.visit_keyed_path(ir, focus, stop)? {
                    return Ok(stopped);
                }
                let items = self.eval(ir, focus)?;
                for item in items.iter() {
                    if stop(self, item.clone())? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        }
    }

    /// Visits the items that a predicate selects by their places, if it does.
    #[inline(never)]
    fn visit_selected(
        &mut self,
        base: &Ir,
        predicate: &Ir,
        focus: Option<&Focus>,
        stop: Stop<'_, 'a>,
    ) -> Result<Option<bool>> {
        if path::is_last(predicate) && !matches!(base.kind, IrKind::Range(..)) {
            let items = self.eval(base, focus)?;
            // The steps for asking for each item.
            self.spend(items.len().saturating_mul(2))?;
            return items.last().map_or(Ok(false), |item| stop(self, item.clone())).map(Some);
        }
        let Some(selection) = selection(predicate) else { return Ok(None) };
        if let (IrKind::Query(query), false) = (&base.kind, selection.needs_size) {
            if let Some(items) = self.known_value(query, focus)? {
                let Some(places) = self.places(&selection, None)? else { return Ok(None) };
                self.spend(1)?;
                return self.visit_part(&items, &places, stop).map(Some);
            }
        }
        if !selection.needs_size && (streams(base) || self.reads(base, focus)?) {
            let Some(places) = self.places(&selection, None)? else { return Ok(None) };
            return self.visit_places(base, &places, focus, stop).map(Some);
        }
        if !selection.needs_size && matches!(base.kind, IrKind::LocalVar { .. } | IrKind::ExternalVar { .. }) {
            let Some(places) = self.places(&selection, None)? else { return Ok(None) };
            let items = self.eval(base, focus)?;
            return self.visit_part(&items, &places, stop).map(Some);
        }
        let Some(items) = self.selected_items(base, predicate, focus)? else { return Ok(None) };
        for item in items.iter() {
            if stop(self, item.clone())? {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    /// Visits the items of the input of a loop with their places, counted from 1, until
    /// `visit` returns true. Those that do not satisfy the condition of the lookup can be
    /// missing.
    #[inline(never)]
    pub(super) fn visit_input(
        &mut self,
        lookup: Option<&Lookup>,
        input: &Ir,
        focus: Option<&Focus>,
        visit: &mut dyn FnMut(&mut Self, Item, i64) -> Result<bool>,
    ) -> Result<VisitedInput> {
        let (found, known) = self.find_input(lookup, input, focus)?;
        if let Some(found) = found {
            return Ok(VisitedInput { stopped: self.visit_found(found, visit)?, is_empty: false });
        }
        let mut at = 0;
        let stopped = self.visit_items(input, focus, &mut |ev, item| {
            at += 1;
            visit(ev, item, at)
        })?;
        self.note_work(known, at.unsigned_abs());
        Ok(VisitedInput { stopped, is_empty: at == 0 })
    }

    /// Visits what an index has of a path, if there is one.
    #[inline(never)]
    fn visit_keyed_path(&mut self, ir: &Ir, focus: Option<&Focus>, stop: Stop<'_, 'a>) -> Result<Option<bool>> {
        let IrKind::Path { lhs, rhs } = &ir.kind else { return Ok(None) };
        let nodes = match self.origin_of_path(lhs, rhs, focus)? {
            Some(origin) => self.nodes_of_path(&origin, lhs, rhs, focus)?,
            None => self.nodes_of_step(lhs, rhs, focus)?,
        };
        let Some(nodes) = nodes else { return Ok(None) };
        for node in nodes {
            self.spend(1)?;
            if stop(self, node)? {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    /// Visits what an index has of a filtered variable, if there is one.
    #[inline(never)]
    fn visit_keyed(
        &mut self,
        base: &Ir,
        predicate: &Ir,
        key: Option<&StepKey>,
        focus: Option<&Focus>,
        stop: Stop<'_, 'a>,
    ) -> Result<Option<bool>> {
        let Some(found) = self.keyed_items(base, predicate, key, focus)? else { return Ok(None) };
        match found {
            Filtered::All(items) => {
                for item in items.iter() {
                    if stop(self, item.clone())? {
                        return Ok(Some(true));
                    }
                }
            }
            Filtered::Found(nodes) => {
                for node in nodes {
                    self.spend(1)?;
                    if stop(self, node)? {
                        return Ok(Some(true));
                    }
                }
            }
        }
        Ok(Some(false))
    }

    /// Whether the focus for an expression needs a size, which takes all items.
    pub(super) fn needs_size(&self, ir: &Ir) -> bool {
        if self.may_read() { reads_size(ir) } else { reads_position(ir) }
    }

    /// Visits the items of `base` that satisfy a predicate.
    pub(super) fn visit_filtered(
        &mut self,
        base: &Ir,
        predicate: &Ir,
        focus: Option<&Focus>,
        stop: Stop<'_, 'a>,
    ) -> Result<bool> {
        self.visit_focused(base, focus, self.needs_size(predicate), &mut |ev, f| {
            Ok(ev.holds(predicate, &f)? && stop(ev, f.item)?)
        })
    }

    /// Visits the items of `base` with the focus that each has. Its size is
    /// only right if the caller says that it matters, because that needs all
    /// items, except for ranges.
    pub(super) fn visit_focused(
        &mut self,
        base: &Ir,
        focus: Option<&Focus>,
        needs_size: bool,
        visit: &mut dyn FnMut(&mut Self, Focus) -> Result<bool>,
    ) -> Result<bool> {
        if let Some(bounds) = self.range_of(base, focus)? {
            let Some(bounds) = bounds else { return Ok(false) };
            let size = usize::try_from(bounds.len()).map_err(|_| Error::dynamic_limit("the range is too long"))?;
            for (i, value) in (bounds.from..=bounds.to).enumerate() {
                self.spend(1)?;
                if visit(self, Focus { item: Item::Atomic(integer(value)), position: i + 1, size })? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        if needs_size {
            let items = self.eval(base, focus)?;
            let size = items.len();
            for (i, item) in items.iter().enumerate() {
                if visit(self, Focus { item: item.clone(), position: i + 1, size })? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let mut position = 0;
        self.visit_items(base, focus, &mut |ev, item| {
            position += 1;
            visit(ev, Focus { item, position, size: position })
        })
    }
}
