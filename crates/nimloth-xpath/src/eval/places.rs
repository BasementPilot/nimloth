//! What a predicate selects if its value is the same for all items, as in `$s[$i - 1]`, `$s[position() = $i to $i + 3]`
//! and `$s[position() != last()]`. It is calculated once then, and not for each item.

use nimloth_xdm::atomic::{ComparisonOp, cast_from_str};
use nimloth_xdm::{AtomicType, AtomicValue, Error, ErrorCategory, Item, Result, Sequence};

use super::path::{
    constant_position, exact_enough, is_last, is_position, position_window, selected_position, usize_position,
};
use super::range::{Bounds, integer};
use super::{Evaluator, Focus};
use crate::compile::ir::{Ir, IrKind};
use crate::compile::keys::is_same_for_all;

/// The places that a predicate selects, counted from 1.
#[derive(Debug)]
pub(super) enum Places {
    /// One, or none if there can be no such place.
    One(Option<usize>),
    /// So many are left out, and at most so many follow.
    Range(usize, Option<usize>),
    AllBut(usize),
    /// In ascending order.
    Several(Vec<usize>),
    /// The value of the predicate is an error, which counts if there is an item.
    Fails(Error),
}

impl Places {
    const NONE: Places = Places::Range(0, Some(0));

    fn all(selected: bool) -> Places {
        if selected { Places::Range(0, None) } else { Places::NONE }
    }

    /// The last place that matters, if it is known.
    pub fn end(&self) -> Option<usize> {
        match self {
            Places::One(place) => Some(place.unwrap_or(0)),
            Places::Range(skip, take) => Some(skip.saturating_add((*take)?)),
            Places::Several(places) => Some(places.last().copied().unwrap_or(0)),
            Places::AllBut(_) => None,
            Places::Fails(_) => Some(1),
        }
    }

    /// Whether the item at a place is selected.
    fn has(&self, place: usize) -> Result<bool> {
        Ok(match self {
            Places::One(one) => *one == Some(place),
            Places::Range(skip, take) => place > *skip && take.is_none_or(|take| place - skip <= take),
            Places::AllBut(one) => *one != place,
            Places::Several(places) => places.binary_search(&place).is_ok(),
            Places::Fails(error) => return Err(error.clone()),
        })
    }

    /// Those that `other` selects as well, unless that is not simple.
    fn and(self, other: Places) -> Option<Places> {
        let as_range = |places: Places| match places {
            Places::One(Some(place)) => Places::Range(place - 1, Some(1)),
            Places::One(None) => Places::NONE,
            other => other,
        };
        match (as_range(self), as_range(other)) {
            (Places::Range(a, first), Places::Range(b, second)) => {
                let end = |skip: usize, take: Option<usize>| take.map_or(usize::MAX, |take| skip.saturating_add(take));
                let (start, end) = (a.max(b), end(a, first).min(end(b, second)));
                Some(Places::Range(start, (end < usize::MAX).then(|| end.saturating_sub(start))))
            }
            _ => None,
        }
    }

    /// The places of those that `next` selects from the ones selected here, unless that is not simple.
    pub fn then(&self, next: &Places) -> Option<Places> {
        let Places::Range(skip, take) = *self else { return None };
        Some(match *next {
            Places::One(None) => Places::NONE,
            Places::One(Some(place)) if take.is_none_or(|take| place <= take) => {
                Places::One(Some(skip.checked_add(place)?))
            }
            Places::One(_) => Places::NONE,
            Places::Range(more, limit) => {
                let left = take.map(|take| take.saturating_sub(more));
                let take = match (left, limit) {
                    (Some(left), Some(limit)) => Some(left.min(limit)),
                    (left, limit) => left.or(limit),
                };
                Places::Range(skip.checked_add(more)?, take)
            }
            _ => return None,
        })
    }

    /// The items at these places.
    pub fn of(self, items: Vec<Item>) -> Result<Vec<Item>> {
        Ok(match self {
            Places::One(place) => place.and_then(|place| items.into_iter().nth(place - 1)).into_iter().collect(),
            Places::Range(skip, take) => items.into_iter().skip(skip).take(take.unwrap_or(usize::MAX)).collect(),
            Places::Fails(error) if !items.is_empty() => return Err(error),
            places => {
                let mut out = Vec::new();
                for (i, item) in items.into_iter().enumerate() {
                    if places.has(i + 1)? {
                        out.push(item);
                    }
                }
                out
            }
        })
    }
}

/// How a predicate selects places.
#[derive(Clone, Copy)]
enum Rule<'i> {
    /// `[$i - 1]`
    Value(&'i Ir),
    /// `[position() = $i]`, or two such conditions with `and`
    Conditions(Condition<'i>, Option<Condition<'i>>),
}

/// A comparison of `position()`, which is on its left.
#[derive(Clone, Copy)]
struct Condition<'i> {
    op: ComparisonOp,
    value: &'i Ir,
    /// Whether it is a general one.
    general: bool,
}

/// A predicate that selects the same places whatever the items are.
#[derive(Clone, Copy)]
pub(super) struct Selection<'i> {
    rule: Rule<'i>,
    /// Whether it has to be known how many items there are.
    pub needs_size: bool,
}

/// Whether a predicate selects places that have to be calculated.
pub(crate) fn is_calculated(predicate: &Ir) -> bool {
    selection(predicate).is_some() && position_window(predicate).is_none() && constant_position(predicate).is_none()
}

/// Finds out whether a predicate is one. Constants and variables are treated where they are evaluated.
pub(super) fn selection(predicate: &Ir) -> Option<Selection<'_>> {
    let (rule, needs_size) = match &predicate.kind {
        IrKind::GeneralCompare(..) | IrKind::ValueCompare(..) | IrKind::CompatibleCompare(..) => {
            let (condition, needs_size) = condition(predicate)?;
            (Rule::Conditions(condition, None), needs_size)
        }
        IrKind::And(a, b) => {
            let ((a, first), (b, second)) = (condition(a)?, condition(b)?);
            (Rule::Conditions(a, Some(b)), first || second)
        }
        IrKind::Arithmetic(..) | IrKind::Unary { .. } => (Rule::Value(predicate), is_same_for_all(predicate)?),
        // Whether these are numbers shows when they are evaluated.
        IrKind::Call { .. }
        | IrKind::Cast { .. }
        | IrKind::Lookup { .. }
        | IrKind::If { .. }
        | IrKind::DynamicCall { .. }
        | IrKind::Filter { .. }
        | IrKind::Query(_)
            if !predicate.ty.never_numeric() && !is_last(predicate) =>
        {
            // With the size all items have to be there, and it would be a waste if they were not needed.
            (Rule::Value(predicate), is_same_for_all(predicate).filter(|needs_size| !needs_size)?)
        }
        _ => return None,
    };
    Some(Selection { rule, needs_size })
}

fn condition(ir: &Ir) -> Option<(Condition<'_>, bool)> {
    let (op, a, b) = match &ir.kind {
        IrKind::GeneralCompare(op, a, b) | IrKind::ValueCompare(op, a, b) | IrKind::CompatibleCompare(op, a, b) => {
            (*op, a, b)
        }
        _ => return None,
    };
    let (op, value) = match (is_position(a), is_position(b)) {
        (true, _) => (op, &**b),
        (_, true) => (op.swapped(), &**a),
        _ => return None,
    };
    let general = matches!(ir.kind, IrKind::GeneralCompare(..));
    let needs_size = match &value.kind {
        IrKind::Range(from, to) if general && op == ComparisonOp::Eq => {
            let (from, to) = (is_same_for_all(from)?, is_same_for_all(to)?);
            from || to
        }
        _ => is_same_for_all(value)?,
    };
    Some((Condition { op, value, general }, needs_size))
}

/// The places whose comparison with a number holds, unless the number is too exact for this.
fn compared(op: ComparisonOp, number: &AtomicValue) -> Option<Places> {
    let place = usize_position(number);
    let (skip, take) = match op {
        ComparisonOp::Eq => return Some(Places::One(place)),
        ComparisonOp::Ne => return Some(place.map_or(Places::all(true), Places::AllBut)),
        _ => {
            let number = exact_enough(number)?;
            if number.is_nan() {
                return Some(Places::NONE);
            }
            let clamp = |f: f64| f.clamp(0.0, 9.0e15) as usize;
            match op {
                ComparisonOp::Lt => (0, Some(clamp(number.ceil() - 1.0))),
                ComparisonOp::Le => (0, Some(clamp(number.floor()))),
                ComparisonOp::Gt => (clamp(number.floor()), None),
                _ => (clamp(number.ceil() - 1.0), None),
            }
        }
    };
    Some(Places::Range(skip, take))
}

/// Errors of a value count if there is an item, but limits always do.
fn failed(error: Error) -> Result<Places> {
    if error.category() == ErrorCategory::Limit { Err(error) } else { Ok(Places::Fails(error)) }
}

impl<'a> Evaluator<'a> {
    /// The places that a predicate selects. Nothing if the items have to be asked. The focus is that of the first
    /// item if the selection needs the size.
    #[inline(never)]
    pub(super) fn places(&mut self, selection: &Selection<'_>, focus: Option<&Focus>) -> Result<Option<Places>> {
        match selection.rule {
            Rule::Value(value) => match self.eval(value, focus) {
                Err(e) => failed(e).map(Some),
                Ok(value) => Ok(Some(match selected_position(&value) {
                    Some(place) => Places::One(place),
                    None => value.effective_boolean_value().map_or_else(Places::Fails, Places::all),
                })),
            },
            Rule::Conditions(first, second) => {
                let Some(first) = self.places_of(first, focus)? else { return Ok(None) };
                let Some(second) = second else { return Ok(Some(first)) };
                Ok(match (first, self.places_of(second, focus)?) {
                    (Places::Fails(error), _) => Some(Places::Fails(error)),
                    // The first condition can be false for all items.
                    (first, Some(second)) => first.and(second),
                    (_, None) => None,
                })
            }
        }
    }

    fn places_of(&mut self, condition: Condition<'_>, focus: Option<&Focus>) -> Result<Option<Places>> {
        let Condition { op, value, general } = condition;
        if let (IrKind::Range(..), true) = (&value.kind, general) {
            let bounds = match self.range_of(value, focus) {
                Err(e) => return failed(e).map(Some),
                Ok(bounds) => bounds.flatten(),
            };
            let Some(Bounds { from, to }) = bounds.filter(|bounds| bounds.to >= 1) else {
                return Ok(Some(Places::NONE));
            };
            let from = from.max(1);
            return Ok(Some(match usize::try_from(from - 1) {
                Ok(skip) => Places::Range(skip, usize::try_from(to - from + 1).ok()),
                Err(_) => Places::NONE,
            }));
        }
        let evaluated = match value.as_const() {
            Some(constant) => Ok(constant.clone()),
            None => self.eval(value, focus),
        };
        let value = match evaluated {
            Err(e) => return failed(e).map(Some),
            Ok(value) => value,
        };
        if let [Item::Atomic(number)] = value.as_slice() {
            if number.is_numeric() {
                return Ok(compared(op, number));
            }
        }
        if !general {
            return Ok(None);
        }
        let atoms = match self.atomize(&value) {
            Err(e) => return failed(e).map(Some),
            Ok(atoms) => atoms,
        };
        let mut numbers = Vec::with_capacity(atoms.len());
        for atom in atoms {
            match atom.into_plain() {
                // Untyped values are compared with numbers as doubles (§3.7.2).
                AtomicValue::UntypedAtomic(text) => match cast_from_str(&text, AtomicType::Double) {
                    Ok(number) => numbers.push(number),
                    Err(_) => return Ok(None),
                },
                number if number.is_numeric() => numbers.push(number),
                _ => return Ok(None),
            }
        }
        Ok(match numbers.as_slice() {
            [] => Some(Places::NONE),
            [number] => compared(op, number),
            _ if op == ComparisonOp::Eq => {
                let mut places: Vec<usize> = numbers.iter().filter_map(usize_position).collect();
                places.sort_unstable();
                places.dedup();
                Some(Places::Several(places))
            }
            _ => None,
        })
    }

    /// The items of `base` that such a predicate selects; nothing if they have to be asked.
    #[inline(never)]
    pub(super) fn selected_items(
        &mut self,
        base: &Ir,
        predicate: &Ir,
        focus: Option<&Focus>,
    ) -> Result<Option<Sequence>> {
        // Those with constants are treated on their own.
        let selection = selection(predicate).filter(|_| position_window(predicate).is_none());
        let Some(selection) = &selection else { return Ok(None) };
        if let Some(bounds) = self.range_of(base, focus)? {
            let Some(bounds) = bounds else { return Ok(Some(Sequence::empty())) };
            let first = Self::first_of_range(bounds)?;
            let Some(places) = self.places(selection, Some(&first))? else { return Ok(None) };
            return self.part_of_range(bounds, places).map(Some);
        }
        if !selection.needs_size {
            let Some(places) = self.places(selection, None)? else { return Ok(None) };
            if let Some(end) = places.end().filter(|end| *end > 0) {
                if let Some(items) = self.first_items(base, focus, end)? {
                    return places.of(items).map(|items| Some(Sequence::from_vec(items)));
                }
            }
            let items = self.eval(base, focus)?;
            return self.part_at(&items, places).map(Some);
        }
        let items = self.eval(base, focus)?;
        let Some(first) = items.first() else { return Ok(Some(items)) };
        let first = Focus { item: first.clone(), position: 1, size: items.len() };
        Ok(Some(match self.places(selection, Some(&first))? {
            Some(places) => self.part_at(&items, places)?,
            // The items are there already, and evaluating `base` again could be expensive.
            None => {
                let items = items.to_vec();
                self.spend(items.len())?;
                Sequence::from_vec(self.apply_predicate(items, predicate)?)
            }
        }))
    }

    fn first_of_range(bounds: Bounds) -> Result<Focus> {
        let size = usize::try_from(bounds.len()).map_err(|_| Error::dynamic_limit("the range is too long"))?;
        Ok(Focus { item: Item::Atomic(integer(bounds.from)), position: 1, size })
    }

    /// The integers of a range at these places.
    fn part_of_range(&mut self, bounds: Bounds, places: Places) -> Result<Sequence> {
        if let Some(part) = within(bounds, &places) {
            return match part {
                Some(Bounds { from, to }) if from == to => Ok(Sequence::from(integer(from))),
                part => self.materialize(part),
            };
        }
        match places {
            Places::Several(places) => {
                self.spend(places.len())?;
                let values = places.iter().map_while(|place| value_at(bounds, *place));
                Ok(values.map(|value| Item::Atomic(integer(value))).collect())
            }
            // There is an item for it.
            Places::Fails(error) => Err(error),
            places => {
                let items = self.materialize(Some(bounds))?;
                self.part_at(&items, places)
            }
        }
    }

    /// The items at these places. Parts of long sequences share their memory.
    pub(super) fn part_at(&mut self, items: &Sequence, places: Places) -> Result<Sequence> {
        let length = items.len();
        let (start, end) = match places {
            Places::One(None) => return Ok(Sequence::empty()),
            Places::One(Some(place)) => (place - 1, place),
            Places::Range(skip, take) => (skip, take.map_or(usize::MAX, |take| skip.saturating_add(take))),
            Places::AllBut(1) => (1, usize::MAX),
            Places::AllBut(place) if place == length => (0, length - 1),
            Places::AllBut(place) if place > length => return Ok(items.clone()),
            Places::AllBut(place) => {
                self.spend(length)?;
                return Ok(items.slice(0, place - 1).followed_by(items.slice(place, usize::MAX)));
            }
            Places::Several(places) => {
                self.spend(places.len())?;
                let all = items.as_slice();
                return Ok(places.iter().filter_map(|place| all.get(place - 1)).cloned().collect());
            }
            Places::Fails(error) if length > 0 => return Err(error),
            Places::Fails(_) => return Ok(Sequence::empty()),
        };
        let part = items.slice(start, end);
        if part.len() < length && part.identity().is_some() {
            self.spend(part.len())?;
        }
        Ok(part)
    }

    /// Visits the items at these places until `stop` returns true. None of them is copied for that.
    pub(super) fn visit_part(
        &mut self,
        items: &Sequence,
        places: &Places,
        stop: &mut dyn FnMut(&mut Self, Item) -> Result<bool>,
    ) -> Result<bool> {
        let all = items.as_slice();
        if let Places::Several(places) = places {
            for item in places.iter().filter_map(|place| all.get(place - 1)) {
                self.spend(1)?;
                if stop(self, item.clone())? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let (skip, end) = match places {
            Places::One(None) => return Ok(false),
            Places::One(Some(place)) => (place - 1, *place),
            Places::Range(skip, take) => (*skip, take.map_or(usize::MAX, |take| skip.saturating_add(take))),
            _ => (0, usize::MAX),
        };
        for (i, item) in all.iter().enumerate().take(end).skip(skip) {
            self.spend(1)?;
            if places.has(i + 1)? && stop(self, item.clone())? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Visits the items of `base` at these places until `stop` returns true.
    pub(super) fn visit_places(
        &mut self,
        base: &Ir,
        places: &Places,
        focus: Option<&Focus>,
        stop: &mut dyn FnMut(&mut Self, Item) -> Result<bool>,
    ) -> Result<bool> {
        if let Some(bounds) = self.range_of(base, focus)? {
            let Some(bounds) = bounds else { return Ok(false) };
            if let Some(part) = within(bounds, places) {
                let Some(Bounds { from, to }) = part else { return Ok(false) };
                for value in from..=to {
                    self.spend(1)?;
                    if stop(self, Item::Atomic(integer(value)))? {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            if let Places::Several(places) = places {
                for value in places.iter().map_while(|place| value_at(bounds, *place)) {
                    self.spend(1)?;
                    if stop(self, Item::Atomic(integer(value)))? {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
        }
        let (mut place, mut stopped) = (0, false);
        let end = places.end().unwrap_or(usize::MAX);
        if end == 0 {
            return Ok(false);
        }
        self.visit_items(base, focus, &mut |ev, item| {
            place += 1;
            stopped = places.has(place)? && stop(ev, item)?;
            Ok(stopped || place >= end)
        })?;
        Ok(stopped)
    }
}

/// The integer at a place of a range, counted from 1.
fn value_at(bounds: Bounds, place: usize) -> Option<i128> {
    let value = bounds.from.checked_add(i128::try_from(place).ok()? - 1)?;
    (value <= bounds.to).then_some(value)
}

/// The part of a range at places without gaps.
fn within(bounds: Bounds, places: &Places) -> Option<Option<Bounds>> {
    let (skip, take) = match places {
        Places::One(None) => return Some(None),
        Places::One(Some(place)) => (*place - 1, Some(1)),
        Places::Range(skip, take) => (*skip, *take),
        _ => return None,
    };
    let from = bounds.from.checked_add(i128::try_from(skip).ok()?)?;
    let last = take.and_then(|take| from.checked_add(i128::try_from(take).ok()? - 1));
    let to = last.map_or(bounds.to, |last| last.min(bounds.to));
    Some((from <= to).then_some(Bounds { from, to }))
}
