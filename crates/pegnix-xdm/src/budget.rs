//! Bounding and cancelling work.
//!
//! Evaluation, regular expressions and validation report what they do to a
//! [`WorkBudget`]. It stops them when the allowed number of steps is used
//! up or when the host cancels them. One step stands for a small, roughly
//! constant amount of work: evaluating one expression node, looking at one
//! tree node, or processing a few dozen characters. The number of steps
//! does not depend on the machine, so a limit gives reproducible results.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::atomic::AtomicValue;
use crate::error::{Error, PegnixCode, Result};
use crate::item::Item;
use crate::sequence::Sequence;

/// How many steps may pass between two looks at the cancellation token.
const CHECK_INTERVAL: u64 = 4096;

/// Cancels running work from another thread. Clones share their state.
///
/// Cancelled work fails with `pgnx:PGNX0008`. A token stays cancelled.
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

    /// The steps taken so far.
    pub fn spent(&self) -> u64 {
        self.limit - self.ready.get() - self.reserve.get()
    }

    /// Takes `steps` steps.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` when fewer are left, and then for every further step;
    /// `pgnx:PGNX0008` after cancellation.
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
    #[inline]
    pub fn spend_items(&self, count: usize) -> Result<()> {
        self.spend(count as u64)
    }

    /// Takes the steps for processing `bytes` bytes of text.
    #[inline]
    pub fn spend_text(&self, bytes: usize) -> Result<()> {
        self.spend(text_cost(bytes))
    }

    #[cold]
    fn refill(&self, steps: u64) -> Result<()> {
        if self.cancellation.as_ref().is_some_and(CancellationToken::is_cancelled) {
            // Later steps must fail as well.
            self.ready.set(0);
            return Err(Error::pegnix(PegnixCode::Cancelled, "the operation was cancelled"));
        }
        let Some(rest) = (self.ready.get() + self.reserve.get()).checked_sub(steps) else {
            self.ready.set(0);
            self.reserve.set(0);
            return Err(Error::dynamic_limit(format!("more than {} steps are needed", self.limit)));
        };
        let ready = rest.min(CHECK_INTERVAL);
        self.ready.set(ready);
        self.reserve.set(rest - ready);
        Ok(())
    }
}

/// The steps for processing `bytes` bytes of text.
fn text_cost(bytes: usize) -> u64 {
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
        _ => 0,
    }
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
        assert_eq!(error.code().local_name(), "PGNX0008");
        let next = WorkBudget::unlimited().with_cancellation(Some(token));
        assert!(next.spend(1).is_err(), "a cancelled token stops new work at once");
    }

    #[test]
    fn costs_of_values() {
        assert_eq!(atomic_cost(&AtomicValue::string("short")), 0);
        assert_eq!(atomic_cost(&AtomicValue::string("x".repeat(3200))), 100);
        assert_eq!(atomic_cost(&AtomicValue::integer(i64::MAX)), 0);
        let big = crate::Integer::pow10(100_000).unwrap();
        assert!(atomic_cost(&AtomicValue::integer(big)) > 1_000_000);
        assert_eq!(sequence_cost(&Sequence::empty()), 0);
    }
}
