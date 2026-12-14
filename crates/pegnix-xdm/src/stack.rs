//! Measured stack-depth protection.
//!
//! Recursive algorithms (parsing nested expressions, compiling and evaluating
//! them) must fail with an error instead of overflowing the thread's stack.
//! Counting nesting levels is unreliable because frame sizes differ widely
//! between debug and release builds, so a [`StackGuard`] measures how far the
//! stack has grown since it was created by comparing addresses of local
//! variables. This is safe Rust; it only reads addresses.

use std::hint::black_box;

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
}
