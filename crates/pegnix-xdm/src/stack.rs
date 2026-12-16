//! Measured stack-depth protection.
//!
//! Recursive algorithms (parsing nested expressions, compiling and evaluating
//! them) must fail with an error instead of overflowing the thread's stack.
//! Counting nesting levels is unreliable because frame sizes differ widely
//! between debug and release builds, so a [`StackGuard`] measures how far the
//! stack has grown since it was created by comparing addresses of local
//! variables. This is safe Rust; it only reads addresses.

use std::cell::Cell;
use std::hint::black_box;

use crate::{Error, PegnixCode, Result};

/// The default stack budget for one recursive operation (512 KiB). The
/// smallest common thread stack is 1 MiB (the Windows main thread), so the
/// default leaves at least half of it for the caller.
pub const DEFAULT_STACK_BUDGET: usize = 512 * 1024;

/// Tracks stack growth relative to the point where it was created.
#[derive(Clone, Copy, Debug)]
pub struct StackGuard {
    base: usize,
    budget: usize,
}

#[inline(never)]
fn current_position() -> usize {
    let marker = 0u8;
    black_box(&marker) as *const u8 as usize
}

impl StackGuard {
    /// Starts measuring from the current stack position.
    #[inline(never)]
    pub fn new(budget: usize) -> Self {
        Self { base: current_position(), budget }
    }

    /// Whether the stack has grown beyond the budget since creation.
    /// Works whichever direction the stack grows.
    pub fn exhausted(&self) -> bool {
        self.base.abs_diff(current_position()) > self.budget
    }
}

/// The stack for programs whose parts call each other deeply, such as
/// templates and functions that are called once for every item of a list.
pub const PROGRAM_STACK: usize = (256 << 20) - RESERVE;

/// What stays free for the functions that do not check the stack.
const RESERVE: usize = 8 << 20;

/// More programs than these do not run inside each other, as each has a
/// stack of its own.
const MAX_PROGRAMS: usize = 16;

thread_local! {
    /// How many programs are running inside each other.
    #[allow(clippy::missing_const_for_thread_local, reason = "it is const")]
    static PROGRAMS: Cell<usize> = const { Cell::new(0) };
}

/// Runs `work` with a stack of its own, or on the current one if no thread
/// can be started. It gets the size of the stack it may use, which is
/// `limit` or [`PROGRAM_STACK`] if that is less.
///
/// # Errors
///
/// `pgnx:PGNX0001` if too many programs run inside each other: those that
/// `fn:transform` and `fn:load-xquery-module` start.
pub fn with_stack<T: Send>(limit: usize, work: impl FnOnce(usize) -> T + Send) -> Result<T> {
    let limit = limit.min(PROGRAM_STACK);
    let depth = PROGRAMS.get() + 1;
    if depth > MAX_PROGRAMS {
        let message = "too many programs start each other with fn:transform or fn:load-xquery-module";
        return Err(Error::pegnix(PegnixCode::LimitExceeded, message));
    }
    let work = move |stack| {
        let before = PROGRAMS.replace(depth);
        let result = work(stack);
        PROGRAMS.set(before);
        result
    };
    let failed = || Error::pegnix(PegnixCode::Resource, "the thread of the program failed");
    let work = std::sync::Mutex::new(Some(work));
    let take = || work.lock().ok().and_then(|mut work| work.take());
    let result = std::thread::scope(|scope| {
        let builder = std::thread::Builder::new().name("pegnix".to_owned()).stack_size(limit + RESERVE);
        match builder.spawn_scoped(scope, || take().map(|work| work(limit))) {
            Ok(thread) => thread.join().map_err(|_| failed()),
            Err(_) => Ok(None),
        }
    })?;
    match result {
        Some(result) => Ok(result),
        None => {
            let work = take().ok_or_else(failed)?;
            Ok(work(limit.min(DEFAULT_STACK_BUDGET)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recurse(guard: &StackGuard, depth: usize) -> usize {
        if guard.exhausted() {
            return depth;
        }
        let padding = black_box([0u8; 256]);
        recurse(guard, depth + 1) + usize::from(padding[0])
    }

    #[test]
    fn detects_growth() {
        let guard = StackGuard::new(64 * 1024);
        assert!(!guard.exhausted());
        let depth = recurse(&guard, 0);
        assert!(depth > 10 && depth < 100_000, "{depth}");
    }

    #[test]
    fn nested_programs_are_limited() {
        fn nest(depth: usize) -> Result<usize> {
            match with_stack(1 << 20, |_| nest(depth + 1)) {
                Ok(result) => result,
                Err(e) if depth < 10 => Err(e),
                Err(_) => Ok(depth),
            }
        }
        assert_eq!(nest(0).unwrap(), MAX_PROGRAMS);
        assert_eq!(with_stack(1 << 20, |stack| stack).unwrap(), 1 << 20);
    }
}
