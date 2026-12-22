//! Functions that the caller of an evaluation answers.

use std::sync::Arc;

use nimloth_xdm::{QName, Result, Sequence, WorkBudget};

/// A call of a function that was declared, but not defined, when the expression
/// was compiled.
#[derive(Clone, Copy, Debug)]
pub struct FunctionCall<'a> {
    name: &'a QName,
    arguments: &'a [Sequence],
    budget: &'a WorkBudget,
    index: usize,
}

impl<'a> FunctionCall<'a> {
    /// A call.
    pub fn new(name: &'a QName, arguments: &'a [Sequence], budget: &'a WorkBudget) -> Self {
        Self { name, arguments, budget, index: 0 }
    }

    /// The same call with the [index](Self::index) of the function.
    #[must_use]
    pub fn with_index(self, index: usize) -> Self {
        Self { index, ..self }
    }

    /// Which of the declared functions is called: 0 for the one that was declared first, 1 for the next
    /// and so on. This way a host finds it in a list, without comparing names.
    pub fn index(&self) -> usize {
        self.index
    }

    /// The expanded name of the function. Functions with the same name differ in
    /// the number of arguments.
    pub fn name(&self) -> &'a QName {
        self.name
    }

    /// The arguments, converted to the types of the parameters.
    pub fn arguments(&self) -> &'a [Sequence] {
        self.arguments
    }

    /// Where the evaluation takes its steps from. A function that works for long
    /// can take some as well, and stops when that fails.
    pub fn budget(&self) -> &'a WorkBudget {
        self.budget
    }
}

/// Answers the calls of declared functions during one evaluation. Every closure
/// that takes a [`FunctionCall`] is one, and it can borrow data of the caller.
///
/// A function runs on the stack of the evaluation, which may be used up to its limit
/// already. One that starts other evaluations or needs much of the stack itself should do
/// that in a thread of its own.
pub trait FunctionHost {
    /// The result of a call. It must be the same whenever the arguments are the
    /// same during an evaluation: a function may be called more or less often,
    /// and in another order, than the expression suggests.
    ///
    /// # Errors
    ///
    /// Any error ends the evaluation, which then fails with it.
    fn call(&self, call: &FunctionCall<'_>) -> Result<Sequence>;
}

/// A host for programs, which have a stack and often a thread of their own, and
/// whose functions can be called when they have ended.
pub type SharedFunctionHost = Arc<dyn FunctionHost + Send + Sync>;

impl<F: Fn(&FunctionCall<'_>) -> Result<Sequence>> FunctionHost for F {
    fn call(&self, call: &FunctionCall<'_>) -> Result<Sequence> {
        self(call)
    }
}
