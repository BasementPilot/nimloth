//! Running queries: variables, functions and the context item.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::{FunctionContext, HostClosure, ModuleLoader, convert_argument};
use nimloth_xdm::node::construct::XQUERY;
use nimloth_xdm::stack::MAX_TAIL_CALLS;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{
    AtomicValue, Error, Item, Node, NodeKind, QName, Result, SchemaComponents, Sequence, WorkBudget, namespaces,
};
use nimloth_xpath::ast::query::ValidationMode;
use nimloth_xpath::{Evaluated, Focus, Host, ProgramContext};
use nimloth_xsd::{NodeValidation, Schema, ValidationCodes};

use crate::function::ModuleFunction;
use crate::home::HomeCell;
use crate::options::is_limit;
use crate::program::{Code, Global, Program, Reference, locate};

/// The state of a value that is computed when it is needed.
#[derive(Clone)]
enum Lazy<T> {
    New,
    /// It is being computed.
    Busy,
    Done(T),
    /// Every use has the same error.
    Failed(Error),
}

impl<T: Clone> Lazy<T> {
    /// What to remember. That something depends on itself is only wrong from there, and limits depend on what else
    /// there is to do.
    fn of(result: &Result<T>) -> Self {
        match result {
            Ok(value) => Lazy::Done(value.clone()),
            Err(error) if error.is("XQDY0054") || is_limit(error) => Lazy::New,
            Err(error) => Lazy::Failed(error.clone()),
        }
    }
}

/// The state of a query.
pub(crate) struct Runtime {
    pub program: Arc<Program>,
    pub xpath: ProgramContext,
    /// The values for external variables.
    pub variables: HashMap<QName, Sequence>,
    /// The context item that the host gives.
    pub given_item: Option<Item>,
    /// For `fn:load-xquery-module` with the same modules and schemas.
    pub loader: Arc<ModuleFunction>,
    globals: RefCell<Vec<Lazy<Sequence>>>,
    context_item: RefCell<Lazy<Option<Item>>>,
    /// For functions that leave the query.
    pub home: HomeCell,
}

impl Host for Runtime {
    fn state(self: Rc<Self>) -> Rc<dyn Any> {
        self
    }

    fn module_loader(&self, given: Option<Arc<dyn ModuleLoader>>) -> Option<Arc<dyn ModuleLoader>> {
        Some(given.unwrap_or_else(|| Arc::clone(&self.loader) as Arc<dyn ModuleLoader>))
    }

    fn export(&self, value: Sequence) -> Result<Sequence> {
        Runtime::export(self, value)
    }

    /// §3.21
    fn validate(&self, node: &Node, how: &ValidationMode, schema: Option<&Arc<dyn SchemaComponents>>) -> Result<Node> {
        let how = match how {
            ValidationMode::Strict => NodeValidation::Strict,
            ValidationMode::Lax => NodeValidation::Lax,
            ValidationMode::Type(ty) => NodeValidation::Type(Arc::clone(ty)),
        };
        if let NodeValidation::Type(ty) = &how {
            let is_untyped = ty.name.as_ref().is_some_and(|n| n.is(Some(namespaces::XS), "untypedAtomic"));
            if is_untyped && node.kind() == NodeKind::Element && node.children().any(|c| c.kind() == NodeKind::Element)
            {
                return Err(Error::new("XPTY0004", "an element of the type xs:untypedAtomic has no children"));
            }
        }
        let codes = ValidationCodes {
            invalid: "XQDY0027",
            undeclared: "XQDY0084",
            typed_root: false,
            document: "XQDY0061",
            ids: "XQDY0027",
        };
        let schema = match schema.and_then(|components| self.program.schema(components)) {
            Some(schema) => schema.clone(),
            None => Schema::builder().build()?,
        };
        schema.validate_node(node, &how, &codes, &XQUERY, self.budget())
    }
}

/// What is needed to run a query.
pub(crate) struct Setup {
    pub program: Arc<Program>,
    pub xpath: ProgramContext,
    pub variables: HashMap<QName, Sequence>,
    pub context_item: Option<Item>,
    pub loader: Arc<ModuleFunction>,
}

impl Runtime {
    pub fn new(setup: Setup) -> Rc<Self> {
        let globals = vec![Lazy::New; setup.program.globals.len()];
        Rc::new(Self {
            program: setup.program,
            xpath: setup.xpath,
            variables: setup.variables,
            given_item: setup.context_item,
            loader: setup.loader,
            globals: RefCell::new(globals),
            context_item: RefCell::new(Lazy::New),
            home: HomeCell::new(),
        })
    }

    pub fn budget(&self) -> &WorkBudget {
        &self.xpath.budget
    }

    fn check_stack(&self) -> Result<()> {
        if self.xpath.guard.exhausted() {
            return Err(Error::dynamic_limit_of(nimloth_xdm::LimitKind::Depth, "functions call each other too deeply"));
        }
        Ok(())
    }

    /// Checks the values that the host gives: also those that the query does
    /// not use must have the declared types.
    pub fn check_given(self: &Rc<Self>) -> Result<()> {
        for global in self.program.globals.iter().filter(|g| g.external) {
            self.given(global)?;
        }
        let declaration = &self.program.context_item;
        if self.given_item.is_some() && (declaration.value.is_none() || declaration.external) {
            self.item()?;
        }
        Ok(())
    }

    /// The value that the host gives for a variable. Untyped values are
    /// converted to its type, as they are in calls of functions.
    fn given(&self, global: &Global) -> Result<Option<Sequence>> {
        let Some(value) = self.variables.get(&global.name).filter(|_| global.external) else { return Ok(None) };
        let Some(ty) = &global.ty else { return Ok(Some(value.clone())) };
        let wrong = |why: &str| {
            let message = format!("the value of ${} is not of its type {ty}{why}", global.name);
            locate(Error::new("XPTY0004", message).with_span(global.span), &global.source)
        };
        let is_untyped = |item: &Item| matches!(item, Item::Atomic(AtomicValue::UntypedAtomic(_)));
        if !value.is_empty() && value.iter().all(is_untyped) {
            let converted = convert_argument(value.clone(), ty, &self.xpath.limits, self.budget());
            return converted
                .map(Some)
                .map_err(|e| if is_limit(&e) { e } else { wrong(&format!(": {}", e.message())) });
        }
        match ty.matches_within(value, self.budget())? {
            true => Ok(Some(value.clone())),
            false => Err(wrong("")),
        }
    }

    /// The value of the query itself.
    pub fn body(self: &Rc<Self>) -> Result<Sequence> {
        let program = Arc::clone(&self.program);
        let Some(body) = &program.body else { return Ok(Sequence::empty()) };
        let focus = self.item()?.map(Focus::on);
        self.eval(body, focus.as_ref(), &[])
    }

    fn eval(self: &Rc<Self>, code: &Code, focus: Option<&Focus>, args: &[Sequence]) -> Result<Sequence> {
        match self.eval_until_call(code, focus, args, false)? {
            Evaluated::Value(value) => Ok(value),
            Evaluated::Call(index, args) => self.call(index, &args),
        }
    }

    fn eval_until_call(
        self: &Rc<Self>,
        code: &Code,
        focus: Option<&Focus>,
        args: &[Sequence],
        leave_call: bool,
    ) -> Result<Evaluated> {
        let host: Rc<dyn Host> = Rc::clone(self) as Rc<dyn Host>;
        let initial = focus.map(|f| &f.item);
        let variables = |index: usize| match code.variables.get(index) {
            Some(Reference::Parameter(index)) => Ok(args.get(*index).cloned().unwrap_or_default()),
            Some(Reference::Global(index)) => self.global(*index),
            None => Ok(Sequence::empty()),
        };
        code.expression.evaluate_until_call(&self.xpath, &host, focus, initial, &variables, leave_call)
    }

    /// Calls a function with converted arguments.
    pub fn call(self: &Rc<Self>, index: usize, args: &[Sequence]) -> Result<Sequence> {
        self.check_stack()?;
        self.budget().spend(1)?;
        let program = Arc::clone(&self.program);
        let Some(function) = program.functions.get(index) else { return Ok(Sequence::empty()) };
        let value = match self.eval_until_call(&function.body, None, args, true)? {
            Evaluated::Value(value) => value,
            Evaluated::Call(next, args) => self.follow(function.result.as_ref(), next, args)?,
        };
        let Some(ty) = &function.result else { return Ok(value) };
        convert_argument(value, ty, &self.xpath.limits, self.budget()).map_err(|e| {
            if !e.is("XPTY0004") {
                return e;
            }
            Error::new("XPTY0004", format!("the result of {}: {}", function.name, e.message()))
        })
    }

    /// The value of a function that ends with the call of another one. If that
    /// has the same type of result, and so on, all of them take the stack of
    /// one. Without a type, the value is what the other function gives.
    #[inline(never)]
    fn follow(
        self: &Rc<Self>,
        result: Option<&SequenceType>,
        mut index: usize,
        mut args: Vec<Sequence>,
    ) -> Result<Sequence> {
        for _ in 0..MAX_TAIL_CALLS {
            let Some(function) = self.program.functions.get(index) else { return Ok(Sequence::empty()) };
            if function.result.is_some() && function.result.as_ref() != result {
                return self.call(index, &args);
            }
            self.budget().spend(1)?;
            match self.eval_until_call(&function.body, None, &args, true)? {
                Evaluated::Value(value) => return Ok(value),
                Evaluated::Call(next, values) => (index, args) = (next, values),
            }
        }
        Err(Error::dynamic_limit_of(nimloth_xdm::LimitKind::Depth, "functions call each other without end"))
    }

    /// The value of a global variable. Its errors are marked: `try` around a
    /// reference does not catch errors in the declaration (§3.17).
    pub fn global(self: &Rc<Self>, index: usize) -> Result<Sequence> {
        let state = self.globals.borrow().get(index).cloned();
        match state {
            Some(Lazy::Done(value)) => return Ok(value),
            Some(Lazy::Failed(error)) => return Err(error),
            Some(Lazy::New) => {}
            Some(Lazy::Busy) | None => {
                let name = self.program.globals.get(index).map(|g| g.name.to_string()).unwrap_or_default();
                return Err(Error::new("XQDY0054", format!("the value of ${name} depends on itself")).in_global());
            }
        }
        if let Some(value) = self.home.get().and_then(|home| home.global(index)) {
            self.set_global(index, Lazy::Done(value.clone()));
            return Ok(value);
        }
        self.set_global(index, Lazy::Busy);
        let value = self.compute_global(index).map_err(Error::in_global).map(|value| match self.home.get() {
            Some(home) => home.remember(index, value),
            None => value,
        });
        self.set_global(index, Lazy::of(&value));
        value
    }

    fn set_global(&self, index: usize, state: Lazy<Sequence>) {
        if let Some(place) = self.globals.borrow_mut().get_mut(index) {
            *place = state;
        }
    }

    /// The values of the variables that are known so far.
    pub fn known_globals(&self) -> Vec<(usize, Sequence)> {
        let globals = self.globals.borrow();
        let known = globals.iter().enumerate().filter_map(|(index, state)| match state {
            Lazy::Done(value) => Some((index, value.clone())),
            _ => None,
        });
        known.collect()
    }

    #[inline(never)]
    fn compute_global(self: &Rc<Self>, index: usize) -> Result<Sequence> {
        self.check_stack()?;
        let program = Arc::clone(&self.program);
        let Some(global) = program.globals.get(index) else { return Ok(Sequence::empty()) };
        let place = |e: Error| locate(e.with_span(global.span), &global.source);
        let value = match (self.given(global)?, &global.value) {
            (Some(value), _) => return Ok(value),
            (None, Some(code)) => {
                // While the context item is being computed there is none.
                let is_busy = matches!(*self.context_item.borrow(), Lazy::Busy);
                let focus = if is_busy { None } else { self.item()?.map(Focus::on) };
                self.eval(code, focus.as_ref(), &[]).map_err(|e| match is_busy && e.is("XPDY0002") {
                    true => Error::new("XQDY0054", "the context item depends on itself").with_cause(e),
                    false => e,
                })?
            }
            (None, None) => {
                let message = format!("there is no value for the external variable ${}", global.name);
                return Err(place(Error::new("XPDY0002", message)));
            }
        };
        match &global.ty {
            Some(ty) if !ty.matches_within(&value, self.budget())? => {
                let message = format!("the value of ${} is not of its type {ty}", global.name);
                Err(place(Error::new("XPTY0004", message)))
            }
            _ => Ok(value),
        }
    }

    /// The context item for the query and its variables (§4.17).
    pub fn item(self: &Rc<Self>) -> Result<Option<Item>> {
        let state = self.context_item.borrow().clone();
        match state {
            Lazy::Done(item) => return Ok(item),
            Lazy::Failed(error) => return Err(error),
            Lazy::New => {}
            Lazy::Busy => return Err(Error::new("XQDY0054", "the context item depends on itself")),
        }
        self.context_item.replace(Lazy::Busy);
        let item = self.compute_item();
        self.context_item.replace(Lazy::of(&item));
        item
    }

    fn compute_item(self: &Rc<Self>) -> Result<Option<Item>> {
        let program = Arc::clone(&self.program);
        let declaration = &program.context_item;
        let item = match &declaration.value {
            Some((code, (span, source))) if !declaration.external || self.given_item.is_none() => {
                let value = self.eval(code, None, &[])?;
                match value.as_slice() {
                    [item] => Some(item.clone()),
                    items => {
                        let message = format!("the context item has {} values", items.len());
                        return Err(locate(Error::new("XPTY0004", message).with_span(*span), source));
                    }
                }
            }
            _ => self.given_item.clone(),
        };
        if let Some(item) = &item {
            let value = Sequence::one(item.clone());
            for (ty, (span, source)) in &declaration.types {
                let ty = SequenceType::one(ty.clone());
                if !ty.matches_within(&value, self.budget())? {
                    let error = Error::new("XPTY0004", format!("the context item is not of the type {ty}"));
                    return Err(locate(error.with_span(*span), source));
                }
            }
        }
        Ok(item)
    }

    /// A value whose functions can be called after the query.
    pub fn export(&self, value: Sequence) -> Result<Sequence> {
        HostClosure::export(value, &self.xpath.guard, self.budget(), &|| {
            let home = self.home();
            Ok(Arc::new(move |ctx: &mut dyn FunctionContext, f: &Item, args| home.call(ctx, f, args)))
        })
    }
}
