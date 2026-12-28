//! `fn:load-xquery-module` (F&O 3.1 §16.3.1).

use std::collections::HashMap;
use std::sync::Arc;

use nimloth_functions::{FunctionContext, ModuleLoader, option_value};
use nimloth_xdm::stack::{StackGuard, with_stack};
use nimloth_xdm::{AtomicValue, Error, Item, QName, Result, Sequence, XdmMap};
use nimloth_xpath::{DynamicContext, ProgramContext, Traces};

use crate::compile::Exports;
use crate::options::is_limit;
use crate::program::Program;
use crate::query::QueryBuilder;
use crate::run::{Runtime, Setup};

/// What `fn:load-xquery-module` does. With
/// [`Resources::set_module_loader`](nimloth_functions::Resources::set_module_loader)
/// XPath expressions and stylesheets get the function; queries always have
/// it.
///
/// Modules take their steps from the expression that loads them, and find
/// the same documents.
///
/// ```
/// use std::sync::Arc;
/// use nimloth_functions::Resources;
/// use nimloth_xpath::{DynamicContext, StaticContext, compile};
/// use nimloth_xquery::{ModuleFunction, Query};
///
/// let modules = Query::builder().module(
///     "urn:shapes",
///     None,
///     "module namespace s = 'urn:shapes';
///      declare function s:square($side) { $side * $side };",
/// );
/// let mut resources = Resources::new();
/// resources.set_module_loader(Some(Arc::new(ModuleFunction::of(modules))));
/// let mut context = DynamicContext::new();
/// context.set_resources(Arc::new(resources));
/// let expression = compile(
///     "load-xquery-module('urn:shapes')?functions(QName('urn:shapes', 'square'))?1(3)",
///     &StaticContext::new(),
/// )?;
/// let result = expression.evaluate(&context)?;
/// assert_eq!(result.first().map(|i| i.string_value()).transpose()?.as_deref(), Some("9"));
/// # Ok::<(), nimloth_xdm::Error>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct ModuleFunction {
    builder: QueryBuilder,
}

impl ModuleFunction {
    /// With the modules that the resources of expressions have.
    pub fn new() -> Self {
        Self::default()
    }

    /// With the modules, schemas and static context of a builder.
    pub fn of(builder: QueryBuilder) -> Self {
        Self { builder }
    }
}

/// The values for a module.
struct Given {
    variables: HashMap<QName, Sequence>,
    context_item: Option<Item>,
}

fn given(ctx: &dyn FunctionContext, options: &Sequence) -> Result<Given> {
    let mut variables = HashMap::new();
    if let Some(Item::Map(map)) = option_value(ctx, options, "variables", "map(*)")?.and_then(|v| v.first().cloned()) {
        for (key, value) in map.entries() {
            let AtomicValue::QName(name) = key.plain() else {
                return Err(Error::new("XPTY0004", "the keys of the option 'variables' must be of the type xs:QName"));
            };
            variables.insert(name.clone(), ctx.export(value.clone())?);
        }
    }
    let item = option_value(ctx, options, "context-item", "item()?")?.unwrap_or_default();
    Ok(Given { variables, context_item: ctx.export(item)?.first().cloned() })
}

/// `FOQM0006` if the options ask for another version of XQuery.
fn check_version(ctx: &dyn FunctionContext, options: &Sequence) -> Result<()> {
    let version = option_value(ctx, options, "xquery-version", "xs:decimal")?;
    let version = version.and_then(|v| v.first().and_then(Item::as_atomic).map(AtomicValue::string_value));
    match version.as_deref() {
        None | Some("1" | "3" | "3.1") => Ok(()),
        Some(version) => Err(Error::new("FOQM0006", format!("there is no processor for XQuery {version}"))),
    }
}

impl ModuleLoader for ModuleFunction {
    fn load(&self, ctx: &mut dyn FunctionContext, uri: &str, options: &Sequence) -> Result<Sequence> {
        if uri.is_empty() {
            return Err(Error::new("FOQM0001", "the namespace of the module is empty"));
        }
        check_version(ctx, options)?;
        // Nobody needs them, but they must have names.
        option_value(ctx, options, "vendor-options", "map(xs:QName, item()*)")?;
        let hints = option_value(ctx, options, "location-hints", "xs:string*")?.unwrap_or_default();
        let hints = hints.iter().map(|i| Ok(Arc::from(i.string_value()?))).collect::<Result<Vec<Arc<str>>>>()?;
        let given = given(ctx, options)?;
        let budget = ctx.budget();
        let builder = self
            .builder
            .clone()
            .resources(Arc::new(ctx.resources().cloned().unwrap_or_default()))
            .called_with(ctx.xml_version())
            .max_steps(budget.remaining())
            .cancellation(budget.cancellation().cloned().unwrap_or_default());
        let (compiled, steps) = builder.library(uri, &hints, ctx.static_base_uri());
        budget.spend(steps)?;
        let compiled = compiled.map_err(|e| {
            if is_limit(&e) {
                return e;
            }
            Error::new("FOQM0003", format!("the module '{uri}' has an error: {}", e.message())).with_cause(e)
        })?;
        let Some((program, exports)) = compiled else {
            return Err(Error::new("FOQM0002", format!("there is no module '{uri}'")));
        };
        let traces = Traces::new();
        let context = DynamicContext::of_call(ctx, &traces)?;
        let result = with_stack(ctx.limits().max_stack_bytes.max(64 << 20), |stack| {
            self.values(program, exports, given, &context, stack)
        });
        traces.pass_on(ctx);
        let (result, steps) = result??;
        ctx.budget().spend(steps)?;
        Ok(Sequence::one(Item::Map(result)))
    }
}

impl ModuleFunction {
    /// The map of variables and functions, and the steps that it took.
    fn values(
        &self,
        program: Program,
        exports: Exports,
        given: Given,
        context: &DynamicContext,
        stack: usize,
    ) -> Result<(XdmMap, u64)> {
        let mut xpath = ProgramContext::new(context)?;
        xpath.guard = StackGuard::new(stack);
        let rt = Runtime::new(Setup {
            program: Arc::new(program),
            xpath,
            variables: given.variables,
            context_item: given.context_item,
            loader: Arc::new(self.clone()),
        });
        rt.check_given().map_err(|e| {
            if !e.is("XPTY0004") {
                return e;
            }
            Error::new("FOQM0005", e.message().to_owned()).with_cause(e)
        })?;
        let mut variables = XdmMap::new();
        for index in exports.globals {
            let value = rt.global(index).and_then(|value| rt.export(value)).map_err(Error::out_of_global)?;
            if let Some(global) = rt.program.globals.get(index) {
                variables.insert(AtomicValue::QName(global.name.clone()), value);
            }
        }
        let mut by_name: Vec<(QName, XdmMap)> = Vec::new();
        for (name, arity, item) in exports.functions {
            let arity = AtomicValue::integer(i64::try_from(arity).unwrap_or(i64::MAX));
            let item = rt.export(Sequence::one(item))?;
            match by_name.iter_mut().find(|(n, _)| *n == name) {
                Some((_, map)) => {
                    map.insert(arity, item);
                }
                None => {
                    let mut map = XdmMap::new();
                    map.insert(arity, item);
                    by_name.push((name, map));
                }
            }
        }
        let mut functions = XdmMap::new();
        for (name, map) in by_name {
            functions.insert(AtomicValue::QName(name), Sequence::one(Item::Map(map)));
        }
        let mut result = XdmMap::new();
        result.insert(AtomicValue::string("variables"), Sequence::one(Item::Map(variables)));
        result.insert(AtomicValue::string("functions"), Sequence::one(Item::Map(functions)));
        Ok((result, rt.budget().spent()))
    }
}
