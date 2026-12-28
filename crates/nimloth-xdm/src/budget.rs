//! Bounding and cancelling work.
//!
//! Parsing, compiling, evaluation, regular expressions, loading schemas and
//! validation report what they do to a [`WorkBudget`]. It stops them when
//! the allowed number of steps is used up or when the host cancels them. One
//! step stands for a small, roughly constant amount of work: evaluating one
//! expression node, looking at one tree node, or processing a few dozen
//! characters. The number of steps does not depend on the machine, so a
//! limit gives reproducible results.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::atomic::{AtomicType, AtomicValue};
use crate::error::{Error, ErrorCategory, LimitKind, NimlothCode, Result};
use crate::item::Item;
use crate::sequence::Sequence;

/// How many steps may pass between two looks at the cancellation token.
const CHECK_INTERVAL: u64 = 4096;

/// Cancels running work from another thread. Clones share their state.
///
/// Cancelled work fails with `nmlt:NMLT0008`. A token stays cancelled.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    /// A token that is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests that all work observing this token stops.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether [`CancellationToken::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The number of steps some work may take, and whether it was cancelled.
///
/// Several evaluations can share one budget, which then bounds all of them
/// together.
#[derive(Debug)]
pub struct WorkBudget {
    limit: u64,
    /// Steps that can be taken before looking at the token again.
    ready: Cell<u64>,
    /// Steps left after those.
    reserve: Cell<u64>,
    cancellation: Option<CancellationToken>,
}

impl WorkBudget {
    /// A budget of `limit` steps; `u64::MAX` means no limit.
    pub fn new(limit: u64) -> Self {
        Self { limit, ready: Cell::new(0), reserve: Cell::new(limit), cancellation: None }
    }

    /// No limit and no cancellation.
    pub fn unlimited() -> Self {
        Self::new(u64::MAX)
    }

    /// Also stops when `token` is cancelled.
    #[must_use]
    pub fn with_cancellation(mut self, token: Option<CancellationToken>) -> Self {
        self.cancellation = token;
        self
    }

    /// What can cancel the work.
    pub fn cancellation(&self) -> Option<&CancellationToken> {
        self.cancellation.as_ref()
    }

    /// The steps taken so far.
    pub fn spent(&self) -> u64 {
        self.limit - self.ready.get() - self.reserve.get()
    }

    /// The steps that are left.
    pub fn remaining(&self) -> u64 {
        self.ready.get() + self.reserve.get()
    }

    /// Runs `work` with at most `limit` of the steps that are left. The
    /// inner result is that of `work`, which can be an error because of
    /// `limit`.
    ///
    /// # Errors
    ///
    /// Like [`WorkBudget::spend`], when this budget itself is used up or
    /// cancelled.
    pub fn within<T>(&self, limit: u64, work: impl FnOnce(&WorkBudget) -> Result<T>) -> Result<Result<T>> {
        let part = WorkBudget::new(limit.min(self.remaining())).with_cancellation(self.cancellation.clone());
        let result = work(&part);
        self.spend(part.spent())?;
        let stopped = result.as_ref().is_err_and(|e| e.category() == ErrorCategory::Limit);
        if stopped && (self.remaining() == 0 || self.is_cancelled()) {
            self.refill(1)?;
        }
        Ok(result)
    }

    fn is_cancelled(&self) -> bool {
        self.cancellation.as_ref().is_some_and(CancellationToken::is_cancelled)
    }

    /// Takes `steps` steps.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` when fewer are left, and then for every further step;
    /// `nmlt:NMLT0008` after cancellation.
    #[inline]
    pub fn spend(&self, steps: u64) -> Result<()> {
        match self.ready.get().checked_sub(steps) {
            Some(rest) => {
                self.ready.set(rest);
                Ok(())
            }
            None => self.refill(steps),
        }
    }

    /// Takes one step for each of `count` items.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if there are not enough steps left, `nmlt:NMLT0008` if the work was
    /// cancelled.
    #[inline]
    pub fn spend_items(&self, count: usize) -> Result<()> {
        self.spend(count as u64)
    }

    /// Takes the steps for processing `bytes` bytes of text.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if there are not enough steps left, `nmlt:NMLT0008` if the work was
    /// cancelled.
    #[inline]
    pub fn spend_text(&self, bytes: usize) -> Result<()> {
        self.spend(text_cost(bytes))
    }

    #[cold]
    fn refill(&self, steps: u64) -> Result<()> {
        if self.is_cancelled() {
            // Later steps must fail as well.
            self.ready.set(0);
            return Err(Error::nimloth(NimlothCode::Cancelled, "the operation was cancelled"));
        }
        let Some(rest) = (self.ready.get() + self.reserve.get()).checked_sub(steps) else {
            self.ready.set(0);
            self.reserve.set(0);
            return Err(Error::dynamic_limit_of(
                LimitKind::Steps,
                format!("more than {} steps are needed", self.limit),
            ));
        };
        let ready = rest.min(CHECK_INTERVAL);
        self.ready.set(ready);
        self.reserve.set(rest - ready);
        Ok(())
    }
}

/// The steps for processing `bytes` bytes of text.
pub fn text_cost(bytes: usize) -> u64 {
    (bytes / 32) as u64
}

/// The steps for one operation on a value, beyond the step for the
/// operation itself: 0 unless the value is large.
pub fn atomic_cost(value: &AtomicValue) -> u64 {
    // Division and conversion of large numbers to and from text are
    // quadratic.
    let digits = |words: u64| words * words / 64;
    match value.plain() {
        AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => text_cost(s.len()),
        AtomicValue::Binary(b, _) => text_cost(b.len()),
        AtomicValue::Integer(i, _) => digits(i.words()),
        AtomicValue::Decimal(d) => digits(d.words()),
        AtomicValue::Duration(d, _) => digits(d.seconds().words()),
        AtomicValue::DateTime(d, _) => digits(d.second().words()),
        _ => 0,
    }
}

/// The steps for writing a number, duration or date as text, beyond those for the length of the text: 0 unless it has
/// very many digits.
pub fn digits_cost(value: &AtomicValue) -> u64 {
    match value.plain() {
        AtomicValue::Integer(..) | AtomicValue::Decimal(_) | AtomicValue::Duration(..) | AtomicValue::DateTime(..) => {
            atomic_cost(value)
        }
        _ => 0,
    }
}

/// The steps for comparing two values or adding one to the other, beyond the step for the operation itself. Only
/// large numbers, durations and dates count, also if just one of them is large: it is converted for the other one.
/// Texts are paid for when they are atomized.
pub fn number_cost(a: &AtomicValue, b: &AtomicValue) -> u64 {
    let cost = |value: &AtomicValue| if is_text(value) { 0 } else { atomic_cost(value) };
    cost(a).max(cost(b))
}

/// The same with texts, which are compared as far as the shorter one goes.
pub fn pair_cost(a: &AtomicValue, b: &AtomicValue) -> u64 {
    if is_text(a) && is_text(b) { atomic_cost(a).min(atomic_cost(b)) } else { number_cost(a, b) }
}

fn is_text(value: &AtomicValue) -> bool {
    matches!(
        value.plain(),
        AtomicValue::String(..) | AtomicValue::UntypedAtomic(_) | AtomicValue::AnyUri(_) | AtomicValue::Binary(..)
    )
}

/// The steps for casting a text to `target`, beyond those for going through the text: 0 unless it can be a number
/// with many digits, for which the time is quadratic.
pub fn cast_cost(value: &AtomicValue, target: AtomicType) -> u64 {
    let (AtomicValue::String(text, _) | AtomicValue::UntypedAtomic(text)) = value.plain() else { return 0 };
    text_cast_cost(text, target)
}

/// [`cast_cost`] of a text.
pub fn text_cast_cost(text: &str, target: AtomicType) -> u64 {
    let has_digits = matches!(
        target.primitive(),
        AtomicType::Decimal | AtomicType::Duration | AtomicType::DateTime | AtomicType::Time
    );
    if !has_digits {
        return 0;
    }
    let words = (text.len() / 9) as u64;
    words * words / 4096
}

/// The steps for going through the items of `value` once, without the
/// content of nodes and the members of maps and arrays.
pub fn sequence_cost(value: &Sequence) -> u64 {
    let cost = |item: &Item| match item {
        Item::Atomic(a) => atomic_cost(a),
        Item::Map(m) => m.len() as u64,
        Item::Array(a) => a.len() as u64,
        Item::Node(_) | Item::Function(_) => 0,
    };
    value.iter().fold(value.len() as u64, |sum, item| sum.saturating_add(cost(item)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_steps() {
        let budget = WorkBudget::new(10_000);
        assert_eq!(budget.spent(), 0);
        for _ in 0..10_000 {
            budget.spend(1).unwrap();
        }
        assert_eq!(budget.spent(), 10_000);
        budget.spend(0).unwrap();
        assert!(budget.spend(1).unwrap_err().is("XPDY0130"));
        assert!(budget.spend(1).unwrap_err().is("XPDY0130"));
    }

    #[test]
    fn stays_exhausted_after_a_large_request() {
        let budget = WorkBudget::new(100);
        assert!(budget.spend(u64::MAX).unwrap_err().is("XPDY0130"));
        assert!(budget.spend(1).is_err());
        assert_eq!(budget.spent(), 100);
    }

    #[test]
    fn unlimited() {
        let budget = WorkBudget::unlimited();
        for _ in 0..1000 {
            budget.spend(1 << 40).unwrap();
        }
        assert_eq!(budget.spent(), 1000 << 40);
    }

    #[test]
    fn cancellation() {
        let token = CancellationToken::new();
        let budget = WorkBudget::unlimited().with_cancellation(Some(token.clone()));
        budget.spend(1).unwrap();
        token.cancel();
        let error = (0..=CHECK_INTERVAL).find_map(|_| budget.spend(1).err()).unwrap();
        assert_eq!(error.code().local_name(), "NMLT0008");
        let next = WorkBudget::unlimited().with_cancellation(Some(token));
        assert!(next.spend(1).is_err(), "a cancelled token stops new work at once");
    }

    #[test]
    fn parts_of_a_budget() {
        let budget = WorkBudget::new(1000);
        assert_eq!(budget.within(100, |b| b.spend(60).map(|()| 7)).unwrap().unwrap(), 7);
        assert_eq!(budget.spent(), 60);
        // The limit of the part is reached.
        assert!(budget.within(100, |b| b.spend(101)).unwrap().unwrap_err().is("XPDY0130"));
        assert_eq!(budget.remaining(), 840);
        // The budget itself is used up.
        assert!(budget.within(5000, |b| b.spend(900)).unwrap_err().is("XPDY0130"));
        assert!(budget.spend(1).is_err());

        let token = CancellationToken::new();
        let budget = WorkBudget::unlimited().with_cancellation(Some(token.clone()));
        let result = budget.within(100_000, |b| {
            token.cancel();
            (0..10_000).try_for_each(|_| b.spend(1))
        });
        assert_eq!(result.unwrap_err().code().local_name(), "NMLT0008");
    }

    #[test]
    fn costs_of_values() {
        assert_eq!(atomic_cost(&AtomicValue::string("short")), 0);
        assert_eq!(atomic_cost(&AtomicValue::string("x".repeat(3200))), 100);
        assert_eq!(atomic_cost(&AtomicValue::integer(i64::MAX)), 0);
        let big = crate::Integer::pow10(100_000).unwrap();
        let number = AtomicValue::integer(big);
        assert!(atomic_cost(&number) > 1_000_000);
        assert_eq!(sequence_cost(&Sequence::empty()), 0);
        let double = AtomicValue::Double(1.0);
        assert_eq!(number_cost(&number, &double), atomic_cost(&number));
        assert_eq!(pair_cost(&double, &number), atomic_cost(&number));
        let text = |n: usize| AtomicValue::string("7".repeat(n));
        assert_eq!((number_cost(&text(3200), &text(3200)), pair_cost(&text(3200), &text(320))), (0, 10));
        assert_eq!(cast_cost(&text(500), AtomicType::Integer), 0);
        assert!(cast_cost(&text(100_000), AtomicType::Byte) > 10_000);
        assert_eq!(cast_cost(&text(100_000), AtomicType::Double), 0, "that is linear");
    }
}
