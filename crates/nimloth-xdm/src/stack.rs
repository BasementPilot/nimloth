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

use crate::{Error, LimitKind, NimlothCode, Result};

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
    /// Starts measuring from the current stack position. Within
    /// [`on_this_stack`] the budget is at most what is left there.
    #[inline(never)]
    pub fn new(budget: usize) -> Self {
        let base = current_position();
        let left = SHARED.get().map(|(top, bytes)| bytes.saturating_sub(top.abs_diff(base)));
        Self { base, budget: left.map_or(budget, |left| budget.min(left)) }
    }

    /// Whether more than half of the budget is used.
    pub fn is_tight(&self) -> bool {
        self.base.abs_diff(current_position()) > self.budget / 2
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

/// More calls in a row than these are taken for an endless recursion, if each
/// is the last thing that a function or template does. They take no stack, so
/// that nothing else would end them.
pub const MAX_TAIL_CALLS: usize = 10_000_000;

/// What stays free for the functions that do not check the stack.
const RESERVE: usize = 8 << 20;

/// More programs than these do not run inside each other, as each has a
/// stack of its own.
const MAX_PROGRAMS: usize = 16;

thread_local! {
    /// Where the stack begins that all programs share, and how much of it they
    /// may use.
    #[allow(clippy::missing_const_for_thread_local, reason = "it is const")]
    static SHARED: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    /// How many programs are running inside each other.
    #[allow(clippy::missing_const_for_thread_local, reason = "it is const")]
    static PROGRAMS: Cell<usize> = const { Cell::new(0) };
}

/// Runs `work`, and all programs that it starts, on the current stack. They
/// may use `bytes` of it together. This is for platforms without threads, such as
/// WebAssembly, and for hosts that do not want any.
pub fn on_this_stack<T>(bytes: usize, work: impl FnOnce() -> T) -> T {
    let before = SHARED.replace(Some((current_position(), bytes)));
    let result = work();
    SHARED.set(before);
    result
}

/// Runs `work` with a stack of its own, or on the current one within
/// [`on_this_stack`] or if no thread can be started. It gets the size of the
/// stack it may use, which is `limit` or [`PROGRAM_STACK`] if that is less, or
/// what there is of the current one.
///
/// # Errors
///
/// `nmlt:NMLT0001` if too many programs run inside each other: those that
/// `fn:transform` and `fn:load-xquery-module` start.
pub fn with_stack<T: Send>(limit: usize, work: impl FnOnce(usize) -> T + Send) -> Result<T> {
    let limit = limit.min(PROGRAM_STACK);
    let depth = PROGRAMS.get() + 1;
    if depth > MAX_PROGRAMS {
        let message = "too many programs start each other with fn:transform or fn:load-xquery-module";
        return Err(Error::limit_of(LimitKind::Depth, message));
    }
    let work = move |stack| {
        let before = PROGRAMS.replace(depth);
        let result = work(stack);
        PROGRAMS.set(before);
        result
    };
    if let Some((_, bytes)) = SHARED.get() {
        return Ok(work(limit.min(bytes)));
    }
    let failed = || Error::nimloth(NimlothCode::Resource, "the thread of the program failed");
    let work = std::sync::Mutex::new(Some(work));
    let take = || work.lock().ok().and_then(|mut work| work.take());
    let result = std::thread::scope(|scope| {
        let builder = std::thread::Builder::new().name("nimloth".to_owned()).stack_size(limit + RESERVE);
        match builder.spawn_scoped(scope, || take().map(|work| work(limit))) {
            Ok(thread) => thread.join().map_err(|_| failed()),
            Err(_) => Ok(None),
        }
    })?;
    match result {
        Some(result) => Ok(result),
        None => {
            let work = take().ok_or_else(failed)?;
            let limit = limit.min(DEFAULT_STACK_BUDGET);
            Ok(on_this_stack(limit, || work(limit)))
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
    #[cfg_attr(target_family = "wasm", ignore = "programs share one stack there")]
    fn nested_programs_are_limited() {
        fn nest(depth: usize) -> Result<usize> {
            match with_stack(1 << 20, |_| nest(depth + 1)) {
                Ok(result) => result,
                Err(e) if depth < 10 => Err(e),
                Err(_) => Ok(depth),
            }
        }
        assert_eq!(nest(0).unwrap(), MAX_PROGRAMS);
        let given = if cfg!(target_family = "wasm") { DEFAULT_STACK_BUDGET } else { 1 << 20 };
        assert_eq!(with_stack(1 << 20, |stack| stack).unwrap(), given);
    }

    #[test]
    fn programs_share_a_stack() {
        /// The depth that programs reach together.
        fn nest(depth: usize) -> usize {
            with_stack(1 << 30, |stack| {
                let guard = StackGuard::new(stack);
                let reached = recurse(&guard, 0);
                if depth == 0 { reached } else { inside(20, depth) }
            })
            .unwrap()
        }
        fn inside(levels: usize, depth: usize) -> usize {
            let padding = black_box([0u8; 256]);
            let result = if levels == 0 { nest(depth - 1) } else { inside(levels - 1, depth) };
            result + usize::from(padding[0])
        }
        on_this_stack(128 * 1024, || {
            assert_eq!(with_stack(1 << 30, |stack| stack).unwrap(), 128 * 1024);
            let depths: Vec<usize> = (0..5).map(nest).collect();
            assert!(depths.windows(2).all(|d| d[0] > d[1]), "{depths:?}");
        });
        assert!(SHARED.get().is_none());
    }
}
