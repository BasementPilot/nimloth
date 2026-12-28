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
use std::sync::{Arc, Mutex, PoisonError};

use nimloth_functions::{EvaluationLimits, FunctionContext, HostClosure};
use nimloth_xdm::stack::{StackGuard, with_stack};
use nimloth_xdm::{Error, Item, QName, Result, Sequence, drop_in_turn};
use nimloth_xpath::{DynamicContext, Host, ProgramContext, SharedDocuments, Traces};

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
    /// The documents that its URIs stand for.
    documents: SharedDocuments,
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
                documents: SharedDocuments::default(),
            };
            self.xpath.documents.share(&home.documents);
            for (index, value) in self.known_globals() {
                home.remember(index, value);
            }
            Arc::new(home)
        });
        Arc::clone(home)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // Among them can be functions that have homes themselves.
        let globals = self.globals.get_mut().unwrap_or_else(PoisonError::into_inner);
        let values = self.variables.drain().map(|(_, value)| value).chain(globals.drain().map(|(_, value)| value));
        let mut items: Vec<Item> = values.flat_map(|mut value| value.take_items()).collect();
        items.extend(self.context_item.take());
        drop_in_turn(items);
    }
}

impl Home {
    /// The value of a global variable from an earlier run.
    pub fn global(&self, index: usize) -> Option<Sequence> {
        self.globals.lock().ok()?.get(&index).cloned()
    }

    /// Keeps the value of a global variable, unless another thread was faster. Returns the one that counts.
    pub fn remember(&self, index: usize, value: Sequence) -> Sequence {
        // A home that kept functions of its own could keep itself.
        if HostClosure::is_in(&value) {
            return value;
        }
        match self.globals.lock() {
            Ok(mut globals) => globals.entry(index).or_insert(value).clone(),
            Err(_) => value,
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
        xpath.documents.share(&self.documents);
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
        let result = result.map_err(Error::out_of_global);
        (result, rt.budget().spent())
    }
}
