//! Functions that leave their query: results, the values of
//! `fn:load-xquery-module` and the options of `fn:transform` can have
//! function items, and those of a query need its variables and other
//! functions.
//!
//! A [`Home`] is what it takes to call them later: a call from elsewhere runs
//! in a new [`Runtime`], which finds the values that global variables already
//! have.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use nimloth_functions::{EvaluationLimits, FunctionContext, HostClosure};
use nimloth_xdm::stack::{StackGuard, with_stack};
use nimloth_xdm::{Item, QName, Result, Sequence};
use nimloth_xpath::{DynamicContext, Host, ProgramContext, Traces};

use crate::function::ModuleFunction;
use crate::program::Program;
use crate::run::{Runtime, Setup};

/// What starts a query again.
pub(crate) struct Home {
    program: Arc<Program>,
    context: DynamicContext,
    limits: EvaluationLimits,
    variables: HashMap<QName, Sequence>,
    context_item: Option<Item>,
    loader: Arc<ModuleFunction>,
    /// The values of global variables.
    globals: Mutex<HashMap<usize, Sequence>>,
}

/// The home of a running query, once it is needed.
pub(crate) type HomeCell = OnceCell<Arc<Home>>;

impl Runtime {
    pub(crate) fn home(&self) -> Arc<Home> {
        let home = self.home.get_or_init(|| {
            let mut context = DynamicContext::new();
            context.set_resources(Arc::clone(&self.xpath.resources));
            context.set_clock(Some(self.xpath.clock.clone()));
            context.set_functions(self.xpath.functions.clone());
            // It was valid for this run.
            let _ = context.set_implicit_timezone(self.xpath.implicit_timezone);
            let home = Home {
                program: Arc::clone(&self.program),
                context,
                limits: self.xpath.limits.clone(),
                variables: self.variables.clone(),
                context_item: self.given_item.clone(),
                loader: Arc::clone(&self.loader),
                globals: Mutex::default(),
            };
            for (index, value) in self.known_globals() {
                home.remember(index, &value);
            }
            Arc::new(home)
        });
        Arc::clone(home)
    }
}

/// Whether a value has functions that belong to a program. A home that kept
/// them could keep itself.
fn has_exported(value: &Sequence) -> bool {
    let mut open = vec![value];
    while let Some(value) = open.pop() {
        for item in value.iter() {
            match item {
                Item::Function(function) if function.as_any().is::<HostClosure>() => return true,
                Item::Array(array) => open.extend(array.members()),
                Item::Map(map) => open.extend(map.entries().map(|(_, value)| value)),
                _ => {}
            }
        }
    }
    false
}

impl Home {
    /// The value of a global variable from an earlier run.
    pub fn global(&self, index: usize) -> Option<Sequence> {
        self.globals.lock().ok()?.get(&index).cloned()
    }

    pub fn remember(&self, index: usize, value: &Sequence) {
        if has_exported(value) {
            return;
        }
        if let Ok(mut globals) = self.globals.lock() {
            globals.insert(index, value.clone());
        }
    }

    pub fn call(
        self: &Arc<Self>,
        ctx: &mut dyn FunctionContext,
        function: &Item,
        args: Vec<Sequence>,
    ) -> Result<Sequence> {
        let caller = ctx.host().and_then(|host| host.downcast::<Runtime>().ok());
        if caller.is_some_and(|rt| rt.home.get().is_some_and(|home| Arc::ptr_eq(home, self))) {
            return ctx.call_function(function, args);
        }
        // The arguments leave the program that calls.
        let args = args.into_iter().map(|a| ctx.export(a)).collect::<Result<Vec<_>>>()?;
        let budget = ctx.budget();
        let mut context = self.context.clone();
        context.set_limits(self.limits.clone().max_steps(budget.remaining()));
        context.set_cancellation(budget.cancellation().cloned());
        let traces = Traces::new();
        context.set_trace(Some(traces.handler()));
        let (result, steps) =
            with_stack(self.limits.max_stack_bytes.max(1 << 20), |stack| match ProgramContext::new(&context) {
                Ok(xpath) => self.run(xpath, stack, function, args),
                Err(e) => (Err(e), 0),
            })?;
        budget.spend(steps)?;
        traces.pass_on(ctx);
        result
    }

    fn run(
        self: &Arc<Self>,
        mut xpath: ProgramContext,
        stack: usize,
        function: &Item,
        args: Vec<Sequence>,
    ) -> (Result<Sequence>, u64) {
        xpath.guard = StackGuard::new(stack);
        let rt = Runtime::new(Setup {
            program: Arc::clone(&self.program),
            xpath,
            variables: self.variables.clone(),
            context_item: self.context_item.clone(),
            loader: Arc::clone(&self.loader),
        });
        let _ = rt.home.set(Arc::clone(self));
        let host: Rc<dyn Host> = Rc::clone(&rt) as Rc<dyn Host>;
        let result = rt.xpath.call(&host, function, args).and_then(|value| rt.export(value));
        (result, rt.budget().spent())
    }
}
