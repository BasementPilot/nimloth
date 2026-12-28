//! The XPath API.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use nimloth_functions::{Clock, FunctionDefinition, FunctionHost, FunctionLibrary, FunctionSignature};
use nimloth_xdm::chars::is_ncname;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{Error, Item, NimlothCode, QName, Result, Sequence};
use nimloth_xpath::{CompiledExpression, DynamicContext, EvaluationLimits, FunctionUse, StaticContext};

use crate::document::Document;

/// Entry point for compiling XPath 3.1 expressions.
#[derive(Debug)]
pub struct XPath;

impl XPath {
    /// Compiles an expression with the default static context.
    ///
    /// # Errors
    ///
    /// A static error (`XPST0003` for wrong syntax, `XPST0008` for a name that is not declared,
    /// `XPST0017` for an unknown function and others) or a type error (`XPTY0004`), with its place
    /// in the source.
    pub fn compile(source: &str) -> Result<Expression> {
        XPath::builder().compile(source)
    }

    /// A builder for expressions that need namespaces or variables.
    pub fn builder() -> XPathBuilder {
        XPathBuilder { context: StaticContext::default() }
    }
}

/// Configures the static context of an expression.
#[derive(Clone, Debug)]
pub struct XPathBuilder {
    context: StaticContext,
}

fn invalid(message: String) -> Error {
    Error::nimloth(NimlothCode::InvalidArgument, message)
}

/// Parses a variable name given by the host: `local`, `prefix:local` or
/// `Q{uri}local`.
fn parse_name(name: &str, namespaces: &HashMap<String, String>) -> Result<QName> {
    let name = name.strip_prefix('$').unwrap_or(name);
    if let Some(rest) = name.strip_prefix("Q{") {
        let (uri, local) = rest.split_once('}').ok_or_else(|| invalid(format!("invalid name '{name}'")))?;
        if !is_ncname(local) {
            return Err(invalid(format!("invalid name '{name}'")));
        }
        return Ok(QName::new(Some(uri), local));
    }
    match name.split_once(':') {
        Some((prefix, local)) if is_ncname(prefix) && is_ncname(local) => {
            let uri = namespaces
                .get(prefix)
                .ok_or_else(|| invalid(format!("namespace prefix '{prefix}' is not declared")))?;
            Ok(QName::with_prefix(Some(prefix), Some(uri), local))
        }
        None if is_ncname(name) => Ok(QName::local(name)),
        _ => Err(invalid(format!("invalid name '{name}'"))),
    }
}

impl XPathBuilder {
    /// Declares a namespace prefix.
    ///
    /// # Errors
    ///
    /// An error if the prefix is not a name, or if it is reserved, such as `xmlns`.
    pub fn namespace(mut self, prefix: &str, uri: &str) -> Result<Self> {
        self.context.declare_namespace(prefix, uri)?;
        Ok(self)
    }

    /// Sets the default namespace for element names in the expression.
    pub fn default_element_namespace(mut self, uri: &str) -> Self {
        self.context.set_default_element_namespace(Some(uri));
        self
    }

    /// Declares an external variable (`name`, `prefix:name` or
    /// `Q{uri}name`) whose value is supplied at evaluation time.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if the name is not valid or its prefix not declared.
    pub fn variable(mut self, name: &str) -> Result<Self> {
        let q = parse_name(name, self.context.namespaces())?;
        self.context.declare_variable(q);
        Ok(self)
    }

    /// Sets the stack budget (in bytes) for compiling the expression. Deeper
    /// nesting fails with `nmlt:NMLT0001` instead of overflowing the stack.
    /// The default (512 KiB) is safe on a 1 MiB thread stack; raise it when
    /// compiling on a thread with a larger stack.
    pub fn stack_budget(mut self, bytes: usize) -> Self {
        self.context.set_max_stack_bytes(bytes);
        self
    }

    /// Sets the static base URI.
    pub fn base_uri(mut self, uri: &str) -> Self {
        self.context.set_base_uri(Some(uri));
        self
    }

    #[cfg(feature = "xsd")]
    /// Makes the types and the element and attribute declarations of a
    /// schema available to the expression (`schema-element(a)`,
    /// `. instance of element(*, my:type)`, `my:type(...)`), and makes
    /// `fn:analyze-string` and `fn:json-to-xml` with `validate` return
    /// typed trees. Documents are not validated on their own: see
    /// [`crate::Schema::validate`].
    pub fn schema(mut self, schema: &crate::Schema) -> Self {
        self.context.set_schema(Some(schema.components()));
        self
    }

    /// Declares the type of the context item, an item type such as
    /// `document-node()`, `element(a)`, `xs:string` or `map(*)`. Declare its
    /// prefixes and the schema before.
    ///
    /// Compiling then reports errors that every context item of this type
    /// leads to. Evaluating with another context item fails with `XPTY0004`.
    /// Misspelled names in paths are no errors: such a path selects nothing.
    ///
    /// ```
    /// use nimloth::XPath;
    ///
    /// let error = XPath::builder().context_item("map(*)")?.compile("price * 2").unwrap_err();
    /// assert_eq!(error.code().local_name(), "XPTY0020"); // `?price` was meant
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Those of a type in an expression, such as `XPST0003` and `XPST0051`.
    pub fn context_item(mut self, item_type: &str) -> Result<Self> {
        self.context.declare_context_item(item_type)?;
        Ok(self)
    }

    /// Declares a function that expressions can call and that is written in Rust.
    ///
    /// `name` is `prefix:name` or `Q{uri}name`: a function needs a namespace. `parameters` and `result` are
    /// types as in expressions, such as `xs:string?` or `element()*`; declare their prefixes and the schema
    /// before. Arguments are converted to the types as for every function, and the result is checked.
    ///
    /// The function must give the same result for the same arguments: it may be called more or less often,
    /// and in another order, than the expression suggests. It takes no steps from the limits for what it does.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if the name is not valid or has no namespace, or if there already is such a function
    /// with as many parameters; those of a type in an expression, such as `XPST0003` and `XPST0051`.
    ///
    /// # Examples
    ///
    /// ```
    /// use nimloth::{AtomicValue, XPath};
    ///
    /// let expression = XPath::builder()
    ///     .namespace("my", "urn:example:functions")?
    ///     .function("my:reverse", &["xs:string"], "xs:string", |arguments| {
    ///         let text = arguments[0].first().map(|item| item.string_value()).transpose()?.unwrap_or_default();
    ///         Ok(AtomicValue::from(text.chars().rev().collect::<String>()).into())
    ///     })?
    ///     .compile("my:reverse('Nimloth')")?;
    /// let result = expression.evaluate_without_context()?;
    /// assert_eq!(result.first().map(|item| item.string_value()).transpose()?.as_deref(), Some("htolmiN"));
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    pub fn function(
        mut self,
        name: &str,
        parameters: &[&str],
        result: &str,
        function: impl Fn(&[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
    ) -> Result<Self> {
        let signature = self.signature(name, parameters, result)?;
        self.register(FunctionDefinition::closure(signature, function))?;
        Ok(self)
    }

    /// Declares a function that every evaluation answers itself, with the
    /// [`FunctionHost`](crate::FunctionHost) given to [`Evaluation::functions`]. That can be a closure which
    /// borrows data of the caller, so that one compiled expression serves all of them.
    ///
    /// Types, names and the conversion of arguments are as for [`function`](Self::function).
    ///
    /// # Errors
    ///
    /// Those of [`function`](Self::function).
    ///
    /// # Examples
    ///
    /// ```
    /// use nimloth::{AtomicValue, Error, FunctionCall, XPath};
    ///
    /// let expression = XPath::builder()
    ///     .namespace("db", "urn:example:db")?
    ///     .declare_function("db:field", &["xs:string"], "xs:string?")?
    ///     .compile("upper-case(db:field('name'))")?;
    ///
    /// for (record, expected) in [([("name", "ada")], "ADA"), ([("name", "grace")], "GRACE")] {
    ///     let host = |call: &FunctionCall<'_>| {
    ///         let key = call.arguments()[0].first().map(|item| item.string_value()).transpose()?.unwrap_or_default();
    ///         let field = record.iter().find(|(name, _)| *name == key);
    ///         field.map(|(_, value)| AtomicValue::from(*value).into()).ok_or_else(|| Error::new("FOER0000", "no such field"))
    ///     };
    ///     let result = expression.context().functions(&host).evaluate()?;
    ///     assert_eq!(result.first().map(|item| item.string_value()).transpose()?.as_deref(), Some(expected));
    /// }
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    pub fn declare_function(mut self, name: &str, parameters: &[&str], result: &str) -> Result<Self> {
        let signature = self.signature(name, parameters, result)?;
        let mut library = FunctionLibrary::clone(self.context.functions());
        library.declare(signature)?;
        self.context.set_functions(Arc::new(library));
        Ok(self)
    }

    /// Takes away all functions with a name, such as `fn:doc`. Expressions that
    /// name them are the static error `XPST0017`, and `fn:function-lookup` does not find them.
    /// A name without a prefix is one in the namespace of `fn`. Another function can take the name
    /// afterwards.
    ///
    /// Other functions still do what they do: whoever blocks `fn:doc` may also want to block
    /// `fn:collection`, `fn:transform` and `fn:load-xquery-module`.
    ///
    /// ```
    /// use nimloth::XPath;
    ///
    /// let error = XPath::builder().block_function("fn:doc")?.compile("doc('a.xml')").unwrap_err();
    /// assert!(error.is("XPST0017"));
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if the name is not valid or there is no such function, so that a mistake in the
    /// name does not go unnoticed. Constructors such as `xs:date` cannot be blocked, as a cast does the same.
    pub fn block_function(mut self, name: &str) -> Result<Self> {
        let mut qname = parse_name(name, self.context.namespaces())?;
        if qname.namespace().is_none() && !name.contains('{') {
            qname = QName::new(Some(nimloth_xdm::namespaces::FN), qname.local_name());
        }
        let mut library = FunctionLibrary::clone(self.context.functions());
        if !library.block(&qname) {
            return Err(invalid(format!("there is no function '{name}' to block")));
        }
        self.context.set_functions(Arc::new(library));
        Ok(self)
    }

    fn signature(&self, name: &str, parameters: &[&str], result: &str) -> Result<FunctionSignature> {
        let qname = parse_name(name, self.context.namespaces())?;
        nimloth_xpath::PreparedContext::new(self.context.clone()).signature(qname, parameters, result)
    }

    fn register(&mut self, function: FunctionDefinition) -> Result<()> {
        let mut library = FunctionLibrary::clone(self.context.functions());
        library.register(function)?;
        self.context.set_functions(Arc::new(library));
        Ok(())
    }

    /// Declares a collation URI that stands for a supported collation
    /// (`target`: the codepoint, HTML ASCII case-insensitive or a UCA
    /// collation URI).
    pub fn collation(mut self, uri: &str, target: &str) -> Self {
        self.context.declare_collation(uri, target);
        self
    }

    /// Sets the default collation (a supported collation URI, or one
    /// declared with [`XPathBuilder::collation`]); `FOCH0002` if unsupported.
    ///
    /// # Errors
    ///
    /// `err:FOCH0002` if the collation is not supported.
    pub fn default_collation(mut self, uri: &str) -> Result<Self> {
        self.context.set_default_collation(uri)?;
        Ok(self)
    }

    /// Declares a decimal format for `fn:format-number`. `name` is `None`
    /// for the default decimal format, or a name (`name`, `prefix:name`
    /// or `Q{uri}name`).
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if the name is not valid, and an error if two characters of the format are
    /// the same.
    pub fn decimal_format(mut self, name: Option<&str>, format: crate::DecimalFormat) -> Result<Self> {
        let name = match name {
            Some(n) => Some(parse_name(n, self.context.namespaces())?),
            None => None,
        };
        format.check()?;
        self.context.set_decimal_format(name, format);
        Ok(self)
    }

    /// Sets the version of XML that the expression follows, XML 1.0 by
    /// default. With XML 1.1 strings can have the controls from U+0001 on.
    /// Documents have a version of their own, and so does the output.
    ///
    /// ```
    /// use nimloth::{XPath, XmlVersion};
    ///
    /// let bell = "codepoints-to-string(7)";
    /// assert!(XPath::compile(bell).and_then(|e| e.evaluate_without_context()).unwrap_err().is("FOCH0001"));
    /// let expression = XPath::builder().xml_version(XmlVersion::V1_1).compile(bell)?;
    /// let result = expression.evaluate_without_context()?;
    /// assert_eq!(result.iter().next().unwrap().string_value()?, "\u{7}");
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    #[must_use]
    pub fn xml_version(mut self, version: crate::XmlVersion) -> Self {
        self.context.set_xml_version(version);
        self
    }

    /// Sets how many steps (see [`crate::WorkBudget`]) compiling the
    /// expression may take; `err:XPDY0130` beyond. There is no limit by
    /// default. [`EvaluationLimits`] has one for the evaluation.
    #[must_use]
    pub fn max_steps(mut self, steps: u64) -> Self {
        self.context.set_max_steps(steps);
        self
    }

    /// Lets `token` cancel the compilation from another thread, which then
    /// fails with `nmlt:NMLT0008`.
    #[must_use]
    pub fn cancellation(mut self, token: crate::CancellationToken) -> Self {
        self.context.set_cancellation(Some(token));
        self
    }

    /// Compiles the expression.
    ///
    /// # Errors
    ///
    /// A static error (`XPST0003` for wrong syntax, `XPST0008` for a name that is not declared,
    /// `XPST0017` for an unknown function and others) or a type error (`XPTY0004`), with its place
    /// in the source.
    pub fn compile(self, source: &str) -> Result<Expression> {
        let compiled = nimloth_xpath::compile(source, &self.context)?;
        Ok(self.finish(compiled))
    }

    /// Like [`XPathBuilder::compile`], with steps from `budget`, which can
    /// be shared with other work. It replaces the step limit and the
    /// cancellation token.
    ///
    /// # Errors
    ///
    /// Those of [`XPathBuilder::compile`]; `err:XPDY0130` if the budget has no steps left,
    /// `nmlt:NMLT0008` if it was cancelled.
    pub fn compile_within(self, source: &str, budget: &crate::WorkBudget) -> Result<Expression> {
        let compiled = nimloth_xpath::compile_within(source, &self.context, budget)?;
        Ok(self.finish(compiled))
    }

    fn finish(self, compiled: CompiledExpression) -> Expression {
        let mut context = self.context;
        // They were for compiling.
        context.set_max_steps(u64::MAX);
        context.set_cancellation(None);
        Expression { compiled: Arc::new(compiled), context: Arc::new(context) }
    }
}

/// A compiled XPath expression: immutable, cheap to clone, and safe to
/// share between threads.
#[derive(Clone)]
pub struct Expression {
    compiled: Arc<CompiledExpression>,
    context: Arc<StaticContext>,
}

impl fmt::Debug for Expression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Expression").field("source", &self.compiled.source()).finish()
    }
}

impl Expression {
    /// Evaluates with the document node of `document` as context item.
    ///
    /// # Errors
    ///
    /// A type error or dynamic error of the expression (such as `FOAR0001` for a division by zero),
    /// or `err:XPDY0130` if a limit is exceeded.
    pub fn evaluate(&self, document: &Document) -> Result<Sequence> {
        self.context().document(document).evaluate()
    }

    /// Evaluates with an absent focus (no context item).
    ///
    /// # Errors
    ///
    /// A type error or dynamic error of the expression (such as `FOAR0001` for a division by zero),
    /// or `err:XPDY0130` if a limit is exceeded. Expressions that need a context item raise
    /// `err:XPDY0002`.
    pub fn evaluate_without_context(&self) -> Result<Sequence> {
        self.context().evaluate()
    }

    /// The external variables that the expression reads, each of them once. Others may be declared
    /// without being used; they need no value.
    ///
    /// ```
    /// use nimloth::XPath;
    ///
    /// let builder = XPath::builder().variable("price")?.variable("tax")?.variable("name")?;
    /// let expression = builder.compile("$price * (1 + $tax) > $price")?;
    /// let names: Vec<&str> = expression.external_variables().iter().map(|name| name.local_name()).collect();
    /// assert_eq!(names, ["price", "tax"]);
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    pub fn external_variables(&self) -> &[QName] {
        self.compiled.external_variables()
    }

    /// Starts configuring a dynamic context for evaluation.
    pub fn context(&self) -> Evaluation<'_> {
        Evaluation { expression: self, dynamic: DynamicContext::new(), functions: None }
    }

    /// The source text.
    pub fn source(&self) -> &str {
        self.compiled.source()
    }

    /// A readable rendering of the compiled expression tree.
    pub fn explain(&self) -> String {
        self.compiled.explain()
    }

    /// The type that every value of the expression has, as far as it is known without
    /// evaluating it: `item()*` if nothing is known. It can become more exact in later versions.
    ///
    /// ```
    /// use nimloth::{ItemType, Occurrence, AtomicType, XPath};
    ///
    /// let ty = XPath::compile("count(//a)")?.static_type();
    /// assert_eq!(ty.to_string(), "xs:integer");
    /// assert_eq!((ty.item, ty.occurrence), (Some(ItemType::Atomic(AtomicType::Integer)), Occurrence::One));
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    pub fn static_type(&self) -> SequenceType {
        self.compiled.static_type()
    }

    /// The functions that the expression names, with the literals among their arguments,
    /// in the order of the source. They are as written, also where the expression was simplified when
    /// it was compiled. Not among them are functions that are only known by their names at run time, as for
    /// `fn:function-lookup`, which is listed itself.
    ///
    /// This parses the source again.
    ///
    /// ```
    /// use nimloth::XPath;
    ///
    /// let expression = XPath::compile("if (exists(@id)) then id('a') else doc(@href)")?;
    /// let uses = expression.function_uses()?;
    /// let names: Vec<&str> = uses.iter().map(|found| found.name.local_name()).collect();
    /// assert_eq!(names, ["exists", "id", "doc"]);
    /// assert_eq!(uses[1].arguments[0].as_ref().map(|value| value.string_value()).as_deref(), Some("a"));
    /// assert!(uses[2].arguments[0].is_none());
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// None for the expressions that Nimloth compiles, unless the stack is nearly used up.
    pub fn function_uses(&self) -> Result<Vec<FunctionUse>> {
        nimloth_xpath::function_uses(self.source(), &self.context)
    }
}

/// A dynamic context under construction for one evaluation.
pub struct Evaluation<'e> {
    expression: &'e Expression,
    dynamic: DynamicContext,
    functions: Option<&'e dyn FunctionHost>,
}

impl fmt::Debug for Evaluation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Evaluation");
        out.field("expression", &self.expression).field("dynamic", &self.dynamic).finish_non_exhaustive()
    }
}

impl<'e> Evaluation<'e> {
    /// Uses the document node of `document` as the context item.
    #[must_use]
    pub fn document(mut self, document: &Document) -> Self {
        self.dynamic.set_context_item(Some(Item::Node(document.root())));
        self
    }

    /// Uses `item` as the context item.
    #[must_use]
    pub fn item(mut self, item: impl Into<Item>) -> Self {
        self.dynamic.set_context_item(Some(item.into()));
        self
    }

    /// Binds a declared external variable.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if the name is not valid or its prefix not declared.
    pub fn variable(mut self, name: &str, value: impl Into<Sequence>) -> Result<Self> {
        let q = parse_name(name, self.expression.context.namespaces())?;
        if !self.expression.context.variables().contains(&q) {
            return Err(invalid(format!("variable ${name} was not declared when compiling the expression")));
        }
        self.dynamic.set_variable(q, value.into());
        Ok(self)
    }

    /// Sets the implicit timezone in minutes east of UTC (default: UTC).
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` for more than 14 hours.
    pub fn implicit_timezone(mut self, minutes: i16) -> Result<Self> {
        self.dynamic.set_implicit_timezone(minutes)?;
        Ok(self)
    }

    /// Answers the calls of the functions that [`XPathBuilder::declare_function`] declared. Without
    /// this, they are the error `err:XPDY0002`.
    ///
    /// An error of `host` ends the evaluation, which fails with it: code, message and
    /// [source](Error::with_source) are unchanged, and the place in the expression is added.
    #[must_use]
    pub fn functions(mut self, host: &'e dyn FunctionHost) -> Self {
        self.functions = Some(host);
        self
    }

    /// Fixes the value of `fn:current-dateTime()`. By default the system
    /// clock is read once per evaluation, if the expression needs the time.
    #[must_use]
    pub fn current_date_time(mut self, value: nimloth_xdm::atomic::DateTime) -> Self {
        self.dynamic.set_current_date_time(Some(value));
        self
    }

    /// Never reads the system clock: `fn:current-dateTime()`, `fn:current-date()` and
    /// `fn:current-time()` are the error `err:XPDY0002`, unless
    /// [`current_date_time`](Self::current_date_time) sets the time afterwards.
    /// `fn:random-number-generator()` without a seed then gives the same numbers in every evaluation.
    ///
    /// On `wasm32-unknown-unknown`, which has no clock, this is the default.
    ///
    /// ```
    /// let expression = nimloth::XPath::compile("current-dateTime()")?;
    /// assert!(expression.context().without_clock().evaluate().unwrap_err().is("XPDY0002"));
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    #[must_use]
    pub fn without_clock(mut self) -> Self {
        self.dynamic.set_clock(Some(Clock::absent()));
        self
    }

    /// Makes external resources (documents, text resources, collections,
    /// environment variables) available to `fn:doc`, `fn:unparsed-text`,
    /// `fn:collection` and friends. Without this, those functions find
    /// nothing; see [`crate::Resources`].
    #[must_use]
    pub fn resources(mut self, resources: std::sync::Arc<crate::Resources>) -> Self {
        self.dynamic.set_resources(resources);
        self
    }

    /// Calls `handler` with the value and the label of every call of
    /// `fn:trace`. Without a handler they are ignored. When and how often
    /// `fn:trace` is called depends on how the expression is optimized.
    ///
    /// ```
    /// use std::sync::{Arc, Mutex};
    ///
    /// let seen = Arc::new(Mutex::new(Vec::new()));
    /// let log = Arc::clone(&seen);
    /// let result = nimloth::XPath::compile("sum(for $i in 1 to 3 return trace($i * $i, 'square'))")?
    ///     .context()
    ///     .trace(move |value, label| {
    ///         if let Ok(mut log) = log.lock() {
    ///             let value = value.first().map(nimloth::serialize_adaptive).unwrap_or_default();
    ///             log.push(format!("{}: {value}", label.unwrap_or_default()));
    ///         }
    ///     })
    ///     .evaluate()?;
    /// assert_eq!(*seen.lock().unwrap(), ["square: 1", "square: 4", "square: 9"]);
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    #[must_use]
    pub fn trace(mut self, handler: impl Fn(&Sequence, Option<&str>) + Send + Sync + 'static) -> Self {
        self.dynamic.set_trace(Some(Arc::new(handler)));
        self
    }

    /// Sets evaluation limits.
    #[must_use]
    pub fn limits(mut self, limits: EvaluationLimits) -> Self {
        self.dynamic.set_limits(limits);
        self
    }

    /// Lets `token` cancel the evaluation from another thread, which then
    /// fails with `nmlt:NMLT0008`.
    ///
    /// ```ignore-wasm32
    /// use nimloth::{CancellationToken, XPath};
    /// use std::time::Duration;
    ///
    /// let expression = XPath::compile("count(for $i in 1 to 1000000000 return $i)")?;
    /// let token = CancellationToken::new();
    /// let timer = token.clone();
    /// std::thread::spawn(move || {
    ///     std::thread::sleep(Duration::from_millis(20));
    ///     timer.cancel();
    /// });
    /// let error = expression.context().cancellation(token).evaluate().unwrap_err();
    /// assert_eq!(error.code().local_name(), "NMLT0008");
    /// # Ok::<(), nimloth::Error>(())
    /// ```
    #[must_use]
    pub fn cancellation(mut self, token: crate::CancellationToken) -> Self {
        self.dynamic.set_cancellation(Some(token));
        self
    }

    /// Evaluates the expression with steps from `budget`, which several
    /// evaluations can share. It replaces `max_steps` of the limits and the
    /// cancellation token.
    ///
    /// # Errors
    ///
    /// Those of [`Evaluation::evaluate`]; `err:XPDY0130` if the budget has no steps left,
    /// `nmlt:NMLT0008` if it was cancelled.
    pub fn evaluate_within(self, budget: &crate::WorkBudget) -> Result<Sequence> {
        self.expression.compiled.evaluate_answered(&self.dynamic, budget, self.functions)
    }

    /// Evaluates the expression.
    ///
    /// # Errors
    ///
    /// A type error or dynamic error of the expression (such as `FOAR0001` for a division by zero),
    /// or `err:XPDY0130` if a limit is exceeded. `err:XPDY0002` if a declared variable has no
    /// value.
    pub fn evaluate(self) -> Result<Sequence> {
        let budget = CompiledExpression::budget(&self.dynamic);
        self.evaluate_within(&budget)
    }
}
