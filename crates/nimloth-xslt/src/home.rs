//! Functions that leave their transformation: raw results and the options
//! of `fn:transform` can have function items, and those of a stylesheet
//! need its global variables, keys and other functions.
//!
//! A [`Home`] is what it takes to start the transformation again. Function
//! items that leave are wrapped with it, and a call from elsewhere runs them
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

use crate::function::TransformFunction;
use crate::ir::Program;
use crate::run::{Call, PreparedDocuments, Runtime, Setup};

/// What starts a transformation again.
pub(crate) struct Home {
    program: Arc<Program>,
    main: usize,
    context: DynamicContext,
    limits: EvaluationLimits,
    parameters: HashMap<QName, Sequence>,
    global_item: Option<Item>,
    evaluate_enabled: bool,
    assertions: bool,
    silent: bool,
    transformer: Arc<TransformFunction>,
    /// The values of global variables: every one has a single value in a transformation (§9.5).
    globals: Mutex<HashMap<usize, Sequence>>,
    documents: PreparedDocuments,
    /// The documents that URIs stand for.
    by_uri: SharedDocuments,
    /// The nodes that functions with `new-each-time="no"` have made, by the arguments: they are the same in all
    /// calls (§10.3.7).
    calls: Mutex<HashMap<Call, Sequence>>,
}

/// The home of a running transformation, once it is needed.
pub(crate) type HomeCell = OnceCell<Arc<Home>>;

impl Runtime {
    fn home(&self) -> Result<Arc<Home>> {
        if let Some(home) = self.home.get() {
            return Ok(Arc::clone(home));
        }
        let mut context = DynamicContext::new();
        context.set_resources(Arc::clone(&self.xpath.resources));
        context.set_clock(Some(self.xpath.clock.clone()));
        context.set_functions(self.xpath.functions.clone());
        context.set_implicit_timezone(self.xpath.implicit_timezone)?;
        let home = Arc::new(Home {
            program: Arc::clone(&self.program),
            main: self.main,
            context,
            limits: self.xpath.limits.clone(),
            parameters: self.parameters.clone(),
            global_item: self.global_item.borrow().clone(),
            evaluate_enabled: self.evaluate_enabled,
            assertions: self.assertions,
            silent: self.silent,
            transformer: Arc::clone(&self.transformer),
            globals: Mutex::default(),
            documents: Arc::clone(&self.prepared_documents),
            by_uri: SharedDocuments::default(),
            calls: Mutex::default(),
        });
        self.xpath.documents.share(&home.by_uri);
        for (call, value) in self.known_calls() {
            home.remember_call(call, value);
        }
        for (index, value) in self.known_globals() {
            home.remember(index, value);
        }
        Ok(Arc::clone(self.home.get_or_init(|| home)))
    }

    /// A value whose functions can be called after the transformation.
    pub(crate) fn export(&self, value: Sequence) -> Result<Sequence> {
        HostClosure::export(value, &self.xpath.guard, self.budget(), &|| {
            let home = self.home()?;
            Ok(Arc::new(move |ctx: &mut dyn FunctionContext, f: &Item, args| home.call(ctx, f, args)))
        })
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // Among them can be functions that have homes themselves.
        let globals = self.globals.get_mut().unwrap_or_else(PoisonError::into_inner);
        let values = self.parameters.drain().map(|(_, value)| value).chain(globals.drain().map(|(_, value)| value));
        let calls = self.calls.get_mut().unwrap_or_else(PoisonError::into_inner);
        let values = values.chain(calls.drain().map(|(_, value)| value));
        let mut items: Vec<Item> = values.flat_map(|mut value| value.take_items()).collect();
        items.extend(self.global_item.take());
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

    /// The result of a function from an earlier call.
    pub fn known_call(&self, call: &Call) -> Option<Sequence> {
        self.calls.lock().ok()?.get(call).cloned()
    }

    /// Keeps the result of a function that has to be the same each time, unless another thread was faster.
    /// Returns the one that counts.
    pub fn remember_call(&self, call: Call, value: Sequence) -> Sequence {
        // Without nodes nobody can tell results apart.
        let has_nodes = value.iter().any(|item| !matches!(item, Item::Atomic(_)));
        let is_fixed = self.program.functions.get(call.0).is_some_and(|f| f.new_each_time == Some(false));
        if !is_fixed || !has_nodes || HostClosure::is_in(&value) {
            return value;
        }
        match self.calls.lock() {
            Ok(mut calls) => calls.entry(call).or_insert(value).clone(),
            Err(_) => value,
        }
    }

    fn call(self: &Arc<Self>, ctx: &mut dyn FunctionContext, function: &Item, args: Vec<Sequence>) -> Result<Sequence> {
        let caller = ctx.host().and_then(|host| host.downcast::<Runtime>().ok());
        if caller.is_some_and(|rt| rt.home.get().is_some_and(|home| Arc::ptr_eq(home, self))) {
            return ctx.call_function(function, args);
        }
        // The arguments leave the program that calls.
        let args = args.into_iter().map(|a| ctx.export(a)).collect::<Result<Vec<_>>>()?;
        self.call_from_outside(ctx, function, args)
    }

    fn call_from_outside(
        self: &Arc<Self>,
        ctx: &mut dyn FunctionContext,
        function: &Item,
        args: Vec<Sequence>,
    ) -> Result<Sequence> {
        let budget = ctx.budget();
        let mut context = self.context.clone();
        context.set_limits(self.limits.clone().max_steps(budget.remaining()));
        context.set_cancellation(budget.cancellation().cloned());
        let traces = Traces::new();
        context.set_trace(Some(traces.handler()));
        let (result, steps) =
            with_stack(self.limits.max_stack_bytes.max(1 << 20), |stack| match ProgramContext::new(&context) {
                Ok(xpath) => self.run(xpath, stack, function, args, &traces),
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
        traces: &Traces,
    ) -> (Result<Sequence>, u64) {
        xpath.guard = StackGuard::new(stack);
        xpath.documents.share(&self.by_uri);
        let rt = Runtime::new(Setup {
            profile: false,
            program: Arc::clone(&self.program),
            main: self.main,
            xpath,
            parameters: self.parameters.clone(),
            output_base: None,
            evaluate_enabled: self.evaluate_enabled,
            assertions: self.assertions,
            silent: self.silent,
            strict_variables: false,
            build_trees: None,
            html_version: None,
            destination: None,
            remembered: crate::transform::REMEMBERED,
            output_change: None,
            transformer: Arc::clone(&self.transformer),
            documents: Arc::clone(&self.documents),
        });
        rt.global_item.replace(self.global_item.clone());
        let _ = rt.home.set(Arc::clone(self));
        let host: Rc<dyn Host> = Rc::clone(&rt) as Rc<dyn Host>;
        let result = rt.xpath.call(&host, function, args);
        // Errors of its global variables are nothing special for who calls.
        let result = result.and_then(|value| rt.export(value)).map_err(Error::out_of_global);
        if !self.silent {
            for message in rt.messages.borrow_mut().drain(..) {
                traces.push(Sequence::one(Item::Node(message.content)), Some("xsl:message"));
            }
        }
        (result, rt.budget().spent())
    }
}
