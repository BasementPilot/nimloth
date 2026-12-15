//! Functions that leave their transformation: raw results and the options
//! of `fn:transform` can have function items, and those of a stylesheet
//! need its global variables, keys and other functions.
//!
//! A [`Home`] is what it takes to start the transformation again. Function
//! items that leave are wrapped with it, and a call from elsewhere runs them
//! in a new [`Runtime`], where global variables are evaluated again.

use std::any::Any;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use pegnix_functions::{EvaluationLimits, FunctionContext, HostClosure, Transformer};
use pegnix_xdm::stack::StackGuard;
use pegnix_xdm::{Error, Item, QName, Result, Sequence, XdmArray, XdmMap};
use pegnix_xpath::{CompiledExpression, DynamicContext, Host, ProgramContext, StaticContext, compile};

use crate::function::TransformFunction;
use crate::ir::Program;
use crate::run::{Runtime, Setup};
use crate::transform::with_stack;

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
        context.set_current_date_time(Some(self.xpath.now.clone()));
        context.set_implicit_timezone(self.xpath.implicit_timezone)?;
        context.set_trace(self.xpath.trace.clone());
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
        Ok(self.exported(&value)?.unwrap_or(value))
    }

    /// `None` if nothing changes.
    fn exported(&self, value: &Sequence) -> Result<Option<Sequence>> {
        self.check_stack()?;
        self.budget().spend(value.len() as u64)?;
        let mut out: Option<Vec<Item>> = None;
        for (index, item) in value.iter().enumerate() {
            if let Some(item) = self.exported_item(item)? {
                out.get_or_insert_with(|| value.as_slice().to_vec())[index] = item;
            }
        }
        Ok(out.map(Sequence::from_vec))
    }

    fn exported_item(&self, item: &Item) -> Result<Option<Item>> {
        match item {
            Item::Function(function) if function.as_any().is::<HostClosure>() => Ok(None),
            Item::Function(_) => {
                let home = self.home()?;
                let closure = HostClosure::new(item.clone(), Arc::new(move |ctx, f, args| home.call(ctx, f, args)));
                Ok(Some(Item::Function(Arc::new(closure))))
            }
            Item::Array(array) => {
                let mut out: Option<Vec<Sequence>> = None;
                for (index, member) in array.members().iter().enumerate() {
                    if let Some(member) = self.exported(member)? {
                        out.get_or_insert_with(|| array.members().to_vec())[index] = member;
                    }
                }
                Ok(out.map(|members| Item::Array(XdmArray::new(members))))
            }
            Item::Map(map) => {
                let mut out: Option<XdmMap> = None;
                for (key, value) in map.entries() {
                    if let Some(value) = self.exported(value)? {
                        out.get_or_insert_with(|| map.clone()).insert(key.clone(), value);
                    }
                }
                Ok(out.map(Item::Map))
            }
            _ => Ok(None),
        }
    }
}

impl Home {
    fn call(self: &Arc<Self>, ctx: &mut dyn FunctionContext, function: &Item, args: Vec<Sequence>) -> Result<Sequence> {
        let caller = ctx.host().and_then(|host| host.downcast::<Runtime>().ok());
        if let Some(rt) = caller {
            if rt.home.get().is_some_and(|home| Arc::ptr_eq(home, self)) {
                return ctx.call_function(function, args);
            }
            // The arguments leave the transformation that calls.
            let args = args.into_iter().map(|a| rt.export(a)).collect::<Result<Vec<_>>>()?;
            return self.call_from_outside(ctx, function, args);
        }
        self.call_from_outside(ctx, function, args)
    }

    fn call_from_outside(
        self: &Arc<Self>,
        ctx: &dyn FunctionContext,
        function: &Item,
        args: Vec<Sequence>,
    ) -> Result<Sequence> {
        let budget = ctx.budget();
        let mut context = self.context.clone();
        context.set_limits(EvaluationLimits { max_steps: budget.remaining(), ..self.limits.clone() });
        context.set_cancellation(budget.cancellation().cloned());
        let (result, steps) =
            with_stack(self.limits.max_stack_bytes.max(1 << 20), |stack| match ProgramContext::new(&context) {
                Ok(xpath) => self.run(xpath, stack, function, args),
                Err(e) => (Err(e), 0),
            })?;
        budget.spend(steps)?;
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
            main: self.main,
            xpath,
            parameters: self.parameters.clone(),
            output_base: None,
            evaluate_enabled: self.evaluate_enabled,
            assertions: self.assertions,
            build_trees: None,
            output_change: None,
            transformer: Arc::clone(&self.transformer),
        });
        rt.global_item.replace(self.global_item.clone());
        let _ = rt.home.set(Arc::clone(self));
        let result = apply().and_then(|apply| {
            let host: Rc<dyn Host> = Rc::clone(&rt) as Rc<dyn Host>;
            let args = Sequence::one(Item::Array(XdmArray::new(args)));
            let function = Sequence::one(function.clone());
            apply.evaluate_hosted(&rt.xpath, &host, None, None, &|index| {
                let name = apply.external_variables().get(index).map(QName::local_name);
                Ok(if name == Some("function") { function.clone() } else { args.clone() })
            })
        });
        let result = result.and_then(|value| rt.export(value));
        (result, rt.budget().spent())
    }
}

/// The expression that calls a function.
fn apply() -> Result<&'static CompiledExpression> {
    static APPLY: OnceLock<Result<CompiledExpression>> = OnceLock::new();
    let compiled = APPLY.get_or_init(|| {
        let mut context = StaticContext::new();
        for name in ["function", "arguments"] {
            context.declare_variable(QName::local(name));
        }
        compile("apply($function, $arguments)", &context)
    });
    compiled.as_ref().map_err(Error::clone)
}

/// `fn:transform` in a transformation: the functions among the options leave
/// it.
pub(crate) struct Nested {
    pub inner: Arc<dyn Transformer>,
}

impl Transformer for Nested {
    fn transform(&self, ctx: &mut dyn FunctionContext, options: &Sequence) -> Result<Sequence> {
        let host: Option<Rc<dyn Any>> = ctx.host();
        match host.and_then(|host| host.downcast::<Runtime>().ok()) {
            Some(rt) => self.inner.transform(ctx, &rt.export(options.clone())?),
            None => self.inner.transform(ctx, options),
        }
    }
}
