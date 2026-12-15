//! `fn:transform` (F&O 3.1 §16.3.2): transformations that expressions start.

use std::sync::{Arc, Mutex};

use pegnix_functions::{FunctionContext, Resources, Transformer, option_value, read_output_map};
use pegnix_xdm::{
    AtomicValue, Error, ErrorCategory, Item, Node, NodeKind, PegnixCode, QName, Result, Sequence, WorkBudget, XdmMap,
    uri,
};
use pegnix_xml::ParseOptions;
use pegnix_xpath::DynamicContext;

use crate::compile::packages::newest_package;
use crate::functions::property;
use crate::loader::{document_element, read_document};
use crate::output::{OutputChange, ResultTree};
use crate::transform::{StylesheetBuilder, Transformation};
use crate::tree::XSL;

/// What `fn:transform` does. With
/// [`Resources::set_transformer`] XPath expressions get the function;
/// stylesheets always have it.
///
/// Transformations take their steps from the expression that starts them,
/// and find the same documents. Values for `fn:trace` and messages of
/// `xsl:message` go to its trace handler, the latter with the label
/// `xsl:message`.
///
/// ```
/// use std::sync::Arc;
/// use pegnix_functions::Resources;
/// use pegnix_xpath::{DynamicContext, StaticContext, compile};
/// use pegnix_xslt::TransformFunction;
///
/// let mut resources = Resources::new();
/// resources.set_transformer(Some(Arc::new(TransformFunction::new())));
/// let mut context = DynamicContext::new();
/// context.set_resources(Arc::new(resources));
/// let expression = compile(
///     "transform(map {
///        'stylesheet-text': '<out xsl:version=\"3.0\" sum=\"{sum(//n)}\"
///             xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\"/>',
///        'source-node': parse-xml('<in><n>1</n><n>2</n></in>')
///      })?output/out/string(@sum)",
///     &StaticContext::new(),
/// )?;
/// let result = expression.evaluate(&context)?;
/// assert_eq!(result.first().map(|i| i.string_value()).transpose()?.as_deref(), Some("3"));
/// # Ok::<(), pegnix_xdm::Error>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct TransformFunction {
    builder: StylesheetBuilder,
}

impl TransformFunction {
    /// Without packages and schemas.
    pub fn new() -> Self {
        Self::default()
    }

    /// With the packages and schemas of a builder.
    pub(crate) fn of(builder: StylesheetBuilder) -> Self {
        Self { builder }
    }

    /// Adds a package for the option `package-name` and `xsl:use-package`.
    #[must_use]
    pub fn package(mut self, package: Node) -> Self {
        self.builder = self.builder.package(package);
        self
    }

    /// Adds a schema document for `xsl:import-schema` without
    /// `schema-location`.
    #[must_use]
    pub fn schema(mut self, document: &Node) -> Self {
        self.builder = self.builder.schema(document);
        self
    }
}

fn wrong(message: impl Into<String>) -> Error {
    Error::new("FOXT0002", message.into())
}

fn unsuitable(message: impl Into<String>) -> Error {
    Error::new("FOXT0001", message.into())
}

/// The manner in which results are delivered.
#[derive(Clone, Copy, PartialEq)]
enum Delivery {
    Default,
    Document,
    Serialized,
    Raw,
}

/// The options of a call.
struct Options<'a> {
    map: &'a Sequence,
    ctx: &'a dyn FunctionContext,
}

impl Options<'_> {
    fn get(&self, name: &str, ty: &str) -> Result<Option<Sequence>> {
        option_value(self.ctx, self.map, name, ty)
    }

    fn item(&self, name: &str, ty: &str) -> Result<Option<Item>> {
        Ok(self.get(name, ty)?.and_then(|v| v.first().cloned()))
    }

    fn string(&self, name: &str) -> Result<Option<String>> {
        self.item(name, "xs:string")?.map(|i| i.string_value()).transpose()
    }

    fn node(&self, name: &str) -> Result<Option<Node>> {
        Ok(self.item(name, "node()")?.and_then(|i| i.as_node().cloned()))
    }

    fn flag(&self, name: &str, default: bool) -> Result<bool> {
        Ok(self.item(name, "xs:boolean")?.map_or(default, |i| is_true(&i)))
    }

    fn name(&self, name: &str) -> Result<Option<QName>> {
        Ok(self.item(name, "xs:QName")?.as_ref().and_then(qname))
    }

    /// The entries of a map whose keys are names.
    fn named(&self, name: &str) -> Result<Vec<(QName, Sequence)>> {
        let Some(Item::Map(map)) = self.item(name, "map(*)")? else { return Ok(Vec::new()) };
        map.entries()
            .map(|(key, value)| match key.plain() {
                AtomicValue::QName(name) => Ok((name.clone(), value.clone())),
                _ => Err(wrong(format!("the keys of the option '{name}' must be of the type xs:QName"))),
            })
            .collect()
    }

    /// `reference` as seen from the call.
    fn resolve(&self, reference: &str) -> Result<String> {
        if uri::is_absolute(reference) {
            return Ok(reference.to_owned());
        }
        let resolved = self.ctx.static_base_uri().and_then(|base| uri::resolve(base, reference));
        resolved.ok_or_else(|| wrong(format!("cannot resolve the URI '{reference}'")))
    }

    /// The one of these options that is there; at most one may be.
    fn exclusive(&self, names: &[&'static str]) -> Result<Option<&'static str>> {
        let Some(Item::Map(map)) = self.map.first() else { return Ok(None) };
        let mut given = names.iter().filter(|n| map.get(&AtomicValue::string(**n)).is_some());
        let first = given.next().copied();
        match (first, given.next()) {
            (Some(a), Some(b)) => Err(wrong(format!("the options '{a}' and '{b}' exclude each other"))),
            _ => Ok(first),
        }
    }

    fn delivery(&self) -> Result<Delivery> {
        Ok(match self.string("delivery-format")?.as_deref() {
            None => Delivery::Default,
            Some("document") => Delivery::Document,
            Some("serialized") => Delivery::Serialized,
            Some("raw") => Delivery::Raw,
            Some(other) => return Err(wrong(format!("there is no delivery format '{other}'"))),
        })
    }
}

fn is_true(item: &Item) -> bool {
    matches!(item.as_atomic().map(AtomicValue::plain), Some(AtomicValue::Boolean(true)))
}

fn qname(item: &Item) -> Option<QName> {
    match item.as_atomic()?.plain() {
        AtomicValue::QName(name) => Some(name.clone()),
        _ => None,
    }
}

/// The module to start with, and the base URI for modules without one.
fn principal_module(
    options: &Options<'_>,
    builder: &StylesheetBuilder,
    resources: &Resources,
    budget: &WorkBudget,
) -> Result<(Node, Option<String>)> {
    let chosen = options.exclusive(&[
        "stylesheet-location",
        "stylesheet-node",
        "stylesheet-text",
        "package-location",
        "package-node",
        "package-text",
        "package-name",
    ])?;
    let chosen = chosen.ok_or_else(|| wrong("there is no stylesheet"))?;
    let base = options.string("stylesheet-base-uri")?.map(|uri| options.resolve(&uri)).transpose()?;
    match chosen {
        "stylesheet-location" | "package-location" => {
            let location = options.resolve(&options.string(chosen)?.unwrap_or_default())?;
            let node = read_document(resources, &location, budget).map_err(|e| {
                let unreadable = e.is("FODC0002");
                if unreadable { wrong(format!("cannot read the stylesheet: {}", e.message())) } else { e }
            })?;
            Ok((node, Some(location)))
        }
        "stylesheet-node" | "package-node" => {
            let node = options.node(chosen)?.filter(|n| matches!(n.kind(), NodeKind::Document | NodeKind::Element));
            Ok((node.ok_or_else(|| wrong("the stylesheet must be a document or an element"))?, base))
        }
        "package-name" => {
            let name = options.string(chosen)?.unwrap_or_default();
            let version = options.string("package-version")?.unwrap_or_else(|| "*".to_owned());
            let found = newest_package(&builder.available(), &name, &version).map_err(wrong)?;
            let found = found.ok_or_else(|| wrong(format!("there is no package '{name}' of version {version}")))?;
            Ok((found, base))
        }
        _ => {
            let text = options.string(chosen)?.unwrap_or_default();
            let parse = ParseOptions { base_uri: base.clone(), line_numbers: true, ..resources.parse_options() };
            let document = pegnix_xml::parse_document_within(text.as_bytes(), &parse, budget)?;
            Ok((document.root(), base))
        }
    }
}

/// `FOXT0001` if the options ask for another processor.
fn check_processor(options: &Options<'_>, module: &Node) -> Result<()> {
    let version = match options.item("xslt-version", "xs:decimal")? {
        Some(version) => Some(version.string_value()?),
        None => document_element(module).and_then(|e| {
            let is_xslt = e.name().is_some_and(|n| n.namespace() == Some(XSL));
            e.attribute(if is_xslt { None } else { Some(XSL) }, "version").map(|a| a.string_value())
        }),
    };
    let version = version.and_then(|v| v.trim().parse::<f64>().ok());
    if version.is_some_and(|v| v > 3.0) {
        return Err(unsuitable("there is no processor for this version of XSLT"));
    }
    for (name, wanted) in options.named("requested-properties")? {
        if name.namespace() != Some(XSL) || name.local_name() == "version" {
            continue;
        }
        let wanted = match wanted.first().and_then(Item::as_atomic).map(AtomicValue::plain) {
            Some(AtomicValue::Boolean(true)) => "yes".to_owned(),
            Some(AtomicValue::Boolean(false)) => "no".to_owned(),
            Some(other) => other.string_value(),
            None => continue,
        };
        let is = property(name.local_name()).unwrap_or_default();
        if is != wanted {
            return Err(unsuitable(format!("the property {} is '{is}', not '{wanted}'", name.lexical())));
        }
    }
    Ok(())
}

/// Sets how the transformation starts.
fn started<'s>(options: &Options<'_>, mut run: Transformation<'s>) -> Result<Transformation<'s>> {
    let entry = options.exclusive(&["initial-function", "initial-template", "initial-mode"])?;
    options.exclusive(&["source-node", "initial-match-selection"])?;
    let source = options.node("source-node")?;
    if let Some(node) = &source {
        run = run.global_context_item(Some(Item::Node(node.root())));
    }
    if let Some(item) = options.item("global-context-item", "item()")? {
        run = run.global_context_item(Some(item));
    }
    let selection = match options.get("initial-match-selection", "item()*")? {
        Some(selection) => Some(selection),
        None => source.map(|node| Sequence::one(Item::Node(node))),
    };
    let unnamed = || wrong("there is no name to start with");
    match entry {
        Some("initial-function") => {
            let Some(Item::Array(arguments)) = options.item("function-params", "array(*)")? else {
                return Err(wrong("the option 'initial-function' needs 'function-params'"));
            };
            let name = options.name("initial-function")?.ok_or_else(unnamed)?;
            run = run.initial_function(name, arguments.members().to_vec());
        }
        Some("initial-template") => {
            run = run.initial_template(options.name("initial-template")?.ok_or_else(unnamed)?);
        }
        _ => {
            if let Some(mode) = options.name("initial-mode")? {
                run = run.initial_mode(Some(mode));
            }
            if let Some(selection) = selection {
                run = run.selection(selection);
            }
        }
    }
    for (name, value) in options.named("stylesheet-params")? {
        run = run.parameter(name, value);
    }
    for (option, tunnel) in [("template-params", false), ("tunnel-params", true)] {
        for (name, value) in options.named(option)? {
            run = run.template_parameter(name, value, tunnel);
        }
    }
    Ok(run)
}

fn delivered(result: &ResultTree, delivery: Delivery) -> Result<Sequence> {
    match delivery {
        Delivery::Serialized => Ok(Sequence::one(Item::Atomic(AtomicValue::string(result.serialize()?)))),
        _ => Ok(result.value().clone()),
    }
}

/// Values and labels for the trace handler.
type Trace = Vec<(Sequence, Option<String>)>;

/// The results of a transformation by key; the first is the principal one.
type Delivered = Vec<(AtomicValue, Sequence)>;

impl TransformFunction {
    /// Compiles and runs the stylesheet. The messages are also there if it
    /// fails.
    fn run(&self, options: &Options<'_>, traced: &Arc<Mutex<Trace>>) -> Result<Delivered> {
        let ctx = options.ctx;
        let resources = Arc::new(ctx.resources().cloned().unwrap_or_default());
        let budget = ctx.budget();
        let delivery = options.delivery()?;
        let (module, base) = principal_module(options, &self.builder, &resources, budget)?;
        check_processor(options, &module)?;
        let mut builder = self
            .builder
            .clone()
            .resources(Arc::clone(&resources))
            .max_steps(budget.remaining())
            .cancellation(budget.cancellation().cloned().unwrap_or_default());
        let base = module.base_uri().or(base);
        if let Some(base) = &base {
            builder = builder.base_uri(base);
        }
        for (name, value) in options.named("static-params")? {
            builder = builder.parameter(name, value);
        }
        let (stylesheet, steps) = builder.compile_counting(&module);
        budget.spend(steps)?;
        let stylesheet = stylesheet?;

        let run = Transformation::new(&stylesheet)
            .context(self.context(options, resources, traced)?)
            .assertions(options.flag("enable-assertions", false)?);
        let mut run = started(options, run)?;
        let key = options.string("base-output-uri")?.map(|uri| options.resolve(&uri)).transpose()?;
        // Without a URI for the principal result, the others are in the
        // directory of the stylesheet.
        let beside = || base.as_deref().and_then(|base| uri::resolve(base, "output"));
        if let Some(uri) = key.clone().or_else(beside) {
            run = run.output_uri(&uri);
        }
        match delivery {
            Delivery::Document => run = run.build_trees(true),
            Delivery::Raw => run = run.build_trees(false),
            Delivery::Default | Delivery::Serialized => run = run.function_trees(),
        }
        if let Some(map) = options.get("serialization-params", "map(*)")? {
            let mut change = OutputChange::default();
            change.names = read_output_map(ctx, &map, &mut change.params)?;
            run = run.output_change(change);
        }
        let messages = options.flag("enable-messages", true)?;
        let outcome = run.run();
        if let (true, Ok(mut traced)) = (messages, traced.lock()) {
            let content = outcome.messages().iter().map(|m| Sequence::one(Item::Node(m.content().clone())));
            traced.extend(content.map(|c| (c, Some("xsl:message".to_owned()))));
        }
        budget.spend(outcome.steps())?;
        let results = outcome.into_result()?;
        let mut out = Vec::new();
        if !results.principal_is_absent() {
            out.push((key.unwrap_or_else(|| "output".to_owned()), delivered(results.principal(), delivery)?));
        }
        for result in results.secondary() {
            out.push((result.uri().unwrap_or_default().to_owned(), delivered(result, delivery)?));
        }
        Ok(out.into_iter().map(|(key, value)| (AtomicValue::string(key), value)).collect())
    }

    /// The context of the call for the transformation.
    fn context(
        &self,
        options: &Options<'_>,
        resources: Arc<Resources>,
        traced: &Arc<Mutex<Trace>>,
    ) -> Result<DynamicContext> {
        let ctx = options.ctx;
        let mut context = DynamicContext::new();
        let mut limits = ctx.limits().clone();
        limits.max_steps = ctx.budget().remaining();
        context.set_limits(limits);
        context.set_cancellation(ctx.budget().cancellation().cloned());
        context.set_resources(resources);
        context.set_current_date_time(Some(ctx.current_date_time().clone()));
        context.set_implicit_timezone(ctx.implicit_timezone())?;
        if options.flag("enable-trace", true)? {
            let traced = Arc::clone(traced);
            context.set_trace(Some(Arc::new(move |value: &Sequence, label: Option<&str>| {
                if let Ok(mut traced) = traced.lock() {
                    traced.push((value.clone(), label.map(str::to_owned)));
                }
            })));
        }
        Ok(context)
    }
}

/// Errors of documents that cannot be read have no code of XSLT.
fn with_standard_code(error: Error) -> Error {
    if error.category() != ErrorCategory::Input {
        return error;
    }
    Error::new("FOXT0003", format!("the transformation failed: {}", error.message())).with_cause(error)
}

impl Transformer for TransformFunction {
    fn transform(&self, ctx: &mut dyn FunctionContext, options: &Sequence) -> Result<Sequence> {
        let traced = Arc::default();
        let results = self.run(&Options { map: options, ctx }, &traced);
        let traced = traced.lock().map(|mut t| std::mem::take(&mut *t)).unwrap_or_default();
        for (value, label) in traced {
            ctx.trace(&value, label.as_deref());
        }
        let mut results = results.map_err(with_standard_code)?;
        let after = Options { map: options, ctx }.item("post-process", "function(xs:string, item()*) as item()*")?;
        if let Some(function) = after {
            for (key, value) in &mut results {
                let arguments = vec![Sequence::one(Item::Atomic(key.clone())), std::mem::take(value)];
                *value = ctx.call_function(&function, arguments)?;
            }
        }
        let mut map = XdmMap::new();
        for (key, value) in results {
            map.insert(key, value);
        }
        Ok(Sequence::one(Item::Map(map)))
    }
}

thread_local! {
    /// How many transformations are running inside each other.
    #[allow(clippy::missing_const_for_thread_local, reason = "it is const")]
    static DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// More than these are not started, as each has a stack of its own.
const MAX_DEPTH: usize = 16;

/// The depth of a transformation that starts now.
pub(crate) fn next_depth() -> Result<usize> {
    match DEPTH.get() {
        depth if depth >= MAX_DEPTH => {
            Err(Error::pegnix(PegnixCode::LimitExceeded, "too many transformations start each other with fn:transform"))
        }
        depth => Ok(depth + 1),
    }
}

/// Runs `work` at a depth.
pub(crate) fn at_depth<T>(depth: usize, work: impl FnOnce() -> T) -> T {
    let before = DEPTH.replace(depth);
    let result = work();
    DEPTH.set(before);
    result
}
