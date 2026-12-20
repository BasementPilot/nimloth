//! Functions that leave their transformation: raw results and the options
//! of `fn:transform` can have function items, and those of a stylesheet
//! need its global variables, keys and other functions.
//!
//! A [`Home`] is what it takes to start the transformation again. Function
//! items that leave are wrapped with it, and a call from elsewhere runs them
//! in a new [`Runtime`], where global variables are evaluated again.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::{EvaluationLimits, FunctionContext, HostClosure};
use nimloth_xdm::stack::{StackGuard, with_stack};
use nimloth_xdm::{Item, QName, Result, Sequence};
use nimloth_xpath::{DynamicContext, Host, ProgramContext, Traces};

use crate::function::TransformFunction;
use crate::ir::Program;
use crate::run::{Runtime, Setup};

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
    transformer: Arc<TransformFunction>,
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
            transformer: Arc::clone(&self.transformer),
        });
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

impl Home {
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
            profile: false,
            program: Arc::clone(&self.program),
            main: self.main,
            xpath,
            parameters: self.parameters.clone(),
            output_base: None,
            evaluate_enabled: self.evaluate_enabled,
            assertions: self.assertions,
            build_trees: None,
            html_version: None,
            destination: None,
            remembered: crate::transform::REMEMBERED,
            output_change: None,
            transformer: Arc::clone(&self.transformer),
        });
        rt.global_item.replace(self.global_item.clone());
        let _ = rt.home.set(Arc::clone(self));
        let host: Rc<dyn Host> = Rc::clone(&rt) as Rc<dyn Host>;
        let result = rt.xpath.call(&host, function, args);
        let result = result.and_then(|value| rt.export(value));
        (result, rt.budget().spent())
    }
}
