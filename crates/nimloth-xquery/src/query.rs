//! The programming interface: compiling queries and running them.

use std::collections::HashMap;
use std::sync::Arc;

use nimloth_functions::{DecimalFormat, FunctionDefinition, FunctionLibrary, Resources, SharedFunctionHost};
use nimloth_xdm::atomic::DateTime;
use nimloth_xdm::stack::{PROGRAM_STACK, StackGuard, with_stack};
use nimloth_xdm::{CancellationToken, Document, Error, Item, Node, QName, Result, Sequence, WorkBudget, XmlVersion};
use nimloth_xml::{OutputParams, serialize_sequence, serialize_to_bytes};
use nimloth_xpath::{DynamicContext, EvaluationLimits, PreparedContext, ProgramContext, StaticContext};

use nimloth_xsd::Schema;

use crate::compile::{Compiler, Exports, Registered, schemas};
use crate::function::ModuleFunction;
use crate::program::Program;
use crate::run::{Runtime, Setup};

/// The namespace of the predeclared prefix `local`.
const LOCAL: &str = "http://www.w3.org/2005/xquery-local-functions";

/// A compiled query. Cloning is cheap.
#[derive(Clone)]
pub struct Query {
    program: Arc<Program>,
    /// For `fn:load-xquery-module` with the same modules and schemas.
    loader: Arc<ModuleFunction>,
}

impl std::fmt::Debug for Query {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Query").field("functions", &self.program.functions.len()).finish()
    }
}

impl Query {
    /// Starts compiling a query that needs modules, schemas or another
    /// static context.
    pub fn builder() -> QueryBuilder {
        QueryBuilder::default()
    }

    /// Compiles a query.
    ///
    /// # Errors
    ///
    /// Static errors, and type errors that are certain.
    pub fn parse(text: &str) -> Result<Query> {
        Self::builder().compile(text)
    }

    /// The external variables of the query and its modules, and whether they
    /// have a default value.
    pub fn external_variables(&self) -> impl Iterator<Item = (&QName, bool)> {
        self.program.globals.iter().filter(|g| g.external).map(|g| (&g.name, g.value.is_some()))
    }

    /// What is suspicious about the schemas that the query and its modules import, but not an error.
    pub fn warnings(&self) -> &[String] {
        &self.program.warnings
    }

    /// A textual rendering of the compiled expressions.
    pub fn explain(&self) -> String {
        let mut out = String::new();
        for global in &self.program.globals {
            if let Some(value) = &global.value {
                out.push_str(&format!("variable ${}\n{}\n", global.name, value.expression.explain()));
            }
        }
        for function in &self.program.functions {
            out.push_str(&format!("function {}\n{}\n", function.name, function.body.expression.explain()));
        }
        if let Some(body) = &self.program.body {
            out.push_str(&format!("query\n{}\n", body.expression.explain()));
        }
        out
    }
}

/// Compiles a [`Query`].
#[derive(Clone)]
pub struct QueryBuilder {
    context: StaticContext,
    resources: Arc<Resources>,
    modules: Vec<Registered>,
    schemas: Vec<Document>,
    scope: Option<Schema>,
    output: Option<OutputParams>,
    max_steps: Option<u64>,
    cancellation: Option<CancellationToken>,
}

impl Default for QueryBuilder {
    fn default() -> Self {
        Self {
            context: Self::default_context(),
            resources: Arc::default(),
            modules: Vec::new(),
            schemas: Vec::new(),
            scope: None,
            output: None,
            max_steps: None,
            cancellation: None,
        }
    }
}

impl std::fmt::Debug for QueryBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueryBuilder").field("modules", &self.modules.len()).finish_non_exhaustive()
    }
}

impl QueryBuilder {
    /// The static context that prologs start with: namespaces, functions,
    /// collations, decimal formats. By default it is
    /// [`QueryBuilder::default_context`]. Its functions can have
    /// declarations that are `external`. It replaces what other methods have
    /// set in the context before, such as namespaces.
    #[must_use]
    pub fn context(mut self, context: StaticContext) -> Self {
        self.context = context;
        self
    }

    /// Declares a namespace, as if each prolog did.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` for prefixes and URIs that cannot be declared.
    pub fn namespace(mut self, prefix: &str, uri: &str) -> Result<Self> {
        self.context.declare_namespace(prefix, uri)?;
        Ok(self)
    }

    /// Sets the default namespace of elements and types.
    #[must_use]
    pub fn default_element_namespace(mut self, uri: &str) -> Self {
        self.context.set_default_element_namespace(Some(uri));
        self
    }

    /// Declares a variable without type that the query can use without
    /// declaring it.
    #[must_use]
    pub fn variable(mut self, name: QName) -> Self {
        self.context.declare_variable(name);
        self
    }

    /// Adds a function that is written in Rust. The query and its modules can call
    /// it without declaring it, or declare it as `external`; one that they define
    /// with the same name and as many parameters is the error `XQST0034`.
    ///
    /// The name needs a namespace. `parameters` and `result` are types as in
    /// queries, such as `xs:string?`; declare their prefixes and schemas before.
    /// Arguments are converted to the types as for every function, and the result is
    /// checked. The function must give the same result for the same arguments: it
    /// may be called more or less often, and in another order, than the query
    /// suggests.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if the name has no namespace, or if there already is such a
    /// function; those of a type, such as `XPST0003` and `XPST0051`.
    pub fn function(
        mut self,
        name: QName,
        parameters: &[&str],
        result: &str,
        function: impl Fn(&[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
    ) -> Result<Self> {
        let signature = PreparedContext::new(self.context.clone()).signature(name, parameters, result)?;
        self.register(FunctionDefinition::closure(signature, function))?;
        Ok(self)
    }

    /// Declares a function that every run answers itself, with the
    /// [host](nimloth_functions::FunctionHost) given to [`Execution::functions`]. All else is as for
    /// [`function`](Self::function).
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use nimloth_functions::FunctionCall;
    /// use nimloth_xdm::{AtomicValue, QName};
    /// use nimloth_xquery::{Execution, Query};
    ///
    /// let query = Query::builder()
    ///     .namespace("db", "urn:example:db")?
    ///     .declare_function(QName::new(Some("urn:example:db"), "customer"), &[], "xs:string")?
    ///     .compile("<to>{db:customer()}</to>")?;
    ///
    /// for customer in ["Ada", "Grace"] {
    ///     let host = move |_: &FunctionCall<'_>| Ok(AtomicValue::from(customer).into());
    ///     let result = Execution::new(&query).functions(Arc::new(host)).run()?;
    ///     assert_eq!(result.serialize()?, format!("<to>{customer}</to>"));
    /// }
    /// # Ok::<(), nimloth_xdm::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Those of [`function`](Self::function).
    pub fn declare_function(mut self, name: QName, parameters: &[&str], result: &str) -> Result<Self> {
        let signature = PreparedContext::new(self.context.clone()).signature(name, parameters, result)?;
        let mut library = FunctionLibrary::clone(self.context.functions());
        library.declare(signature)?;
        self.context.set_functions(Arc::new(library));
        Ok(self)
    }

    fn register(&mut self, function: FunctionDefinition) -> Result<()> {
        let mut library = FunctionLibrary::clone(self.context.functions());
        library.register(function)?;
        self.context.set_functions(Arc::new(library));
        Ok(())
    }

    /// Declares a collation URI that stands for a supported collation.
    #[must_use]
    pub fn collation(mut self, uri: &str, target: &str) -> Self {
        self.context.declare_collation(uri, target);
        self
    }

    /// Sets the default collation.
    ///
    /// # Errors
    ///
    /// `FOCH0002` for unknown collations.
    pub fn default_collation(mut self, uri: &str) -> Result<Self> {
        self.context.set_default_collation(uri)?;
        Ok(self)
    }

    /// Declares a decimal format for `fn:format-number`; `None` is the
    /// default one. With one in which a character has several meanings, no
    /// query can be compiled (`XQST0098`).
    #[must_use]
    pub fn decimal_format(mut self, name: Option<QName>, format: DecimalFormat) -> Self {
        self.context.set_decimal_format(name, format);
        self
    }

    /// The default static context: the prefixes `xml`, `xs`, `xsi`, `fn` and
    /// `local`, and also `math`, `map`, `array` and `err`.
    pub fn default_context() -> StaticContext {
        let mut context = StaticContext::new();
        // The prefix and the URI are valid.
        let _ = context.declare_namespace("local", LOCAL);
        context
    }

    /// Where modules, schemas and parameter documents come from. By default,
    /// none are available.
    #[must_use]
    pub fn resources(mut self, resources: Arc<Resources>) -> Self {
        self.resources = resources;
        self
    }

    /// Registers a library module with its target namespace. Imports find it
    /// by its location, or without one by the namespace.
    #[must_use]
    pub fn module(mut self, namespace: &str, location: Option<&str>, text: &str) -> Self {
        let location = location.map(str::to_owned);
        self.modules.push(Registered { namespace: namespace.to_owned(), location, text: Arc::from(text) });
        self
    }

    /// Adds a schema document for `import schema`, which finds it by its URI
    /// or its target namespace.
    #[must_use]
    pub fn schema(mut self, document: &Node) -> Self {
        self.schemas.push(document.document().clone());
        self
    }

    /// Makes the declarations and types of a schema available without
    /// `import schema`. Modules that import schemas have only those.
    #[must_use]
    pub fn scope(mut self, schema: &Schema) -> Self {
        self.context.set_schema(Some(schema.components()));
        self.scope = Some(schema.clone());
        self
    }

    /// The serialization parameters that count unless the prolog declares
    /// others. By default they are those of [`OutputParams`]: the result is
    /// written as XML without an XML declaration.
    #[must_use]
    pub fn output(mut self, params: OutputParams) -> Self {
        self.output = Some(params);
        self
    }

    /// The URI of the query: its static base URI, unless the prolog declares
    /// one.
    #[must_use]
    pub fn base_uri(mut self, uri: &str) -> Self {
        self.context.set_base_uri(Some(uri));
        self
    }

    /// Sets the version of XML that the query follows, XML 1.0 by default (see
    /// [`StaticContext::set_xml_version`]). Documents have a version of their
    /// own, and so does the output.
    #[must_use]
    pub fn xml_version(mut self, version: XmlVersion) -> Self {
        self.context.set_xml_version(version);
        self
    }

    /// Follows XML 1.1 if an expression that does so needs the program.
    pub(crate) fn called_with(mut self, version: XmlVersion) -> Self {
        self.context.set_xml_version(self.context.xml_version().max(version));
        self
    }

    /// Limits the number of steps (see [`WorkBudget`]).
    #[must_use]
    pub fn max_steps(mut self, steps: u64) -> Self {
        self.max_steps = Some(steps);
        self
    }

    /// Cancels the compilation from another thread (`nmlt:NMLT0008`).
    #[must_use]
    pub fn cancellation(mut self, token: CancellationToken) -> Self {
        self.cancellation = Some(token);
        self
    }

    /// Compiles a query.
    ///
    /// # Errors
    ///
    /// Static errors (`XPST*`, `XQST*`), and type errors that are certain.
    pub fn compile(self, text: &str) -> Result<Query> {
        for format in self.context.decimal_formats().values() {
            format.check().map_err(|e| Error::new("XQST0098", e.message()))?;
        }
        let loader = Arc::new(ModuleFunction::of(Self { resources: Arc::default(), ..self.clone() }));
        let program = self.with_compiler(|compiler| compiler.query(text)).0?;
        Ok(Query { program: Arc::new(program), loader })
    }

    /// Compiles library modules on their own. Also gives the steps that it
    /// took.
    pub(crate) fn library(
        self,
        namespace: &str,
        locations: &[Arc<str>],
        base: Option<&str>,
    ) -> (Result<Option<(Program, Exports)>>, u64) {
        self.with_compiler(|compiler| compiler.library(namespace, locations, base))
    }

    fn with_compiler<T: Send>(&self, work: impl FnOnce(Compiler<'_>) -> Result<T> + Send) -> (Result<T>, u64) {
        let result = with_stack(PROGRAM_STACK, |stack| {
            let budget =
                WorkBudget::new(self.max_steps.unwrap_or(u64::MAX)).with_cancellation(self.cancellation.clone());
            let result = work(Compiler {
                context: &self.context,
                scope: self.scope.as_ref(),
                modules: &self.modules,
                output: self.output.as_ref(),
                resources: &self.resources,
                schemas: schemas(&self.schemas, &self.resources, &budget),
                budget: &budget,
                stack,
                units: Vec::new(),
                places: HashMap::new(),
            });
            (result, budget.spent())
        });
        result.unwrap_or_else(|e| (Err(e), 0))
    }
}

/// A query to be run.
#[derive(Clone)]
pub struct Execution<'q> {
    query: &'q Query,
    context: DynamicContext,
    variables: HashMap<QName, Sequence>,
    context_item: Option<Item>,
    max_stack_bytes: usize,
}

impl std::fmt::Debug for Execution<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Execution").field("query", &self.query).finish()
    }
}

impl<'q> Execution<'q> {
    /// With the default settings: no resources, no limits, no context item.
    pub fn new(query: &'q Query) -> Self {
        Self {
            query,
            context: DynamicContext::new(),
            variables: HashMap::new(),
            context_item: None,
            max_stack_bytes: PROGRAM_STACK,
        }
    }

    /// Limits the resources that the query may use. The limit of the stack
    /// does not count here (see [`Execution::max_stack_bytes`]).
    #[must_use]
    pub fn limits(mut self, limits: EvaluationLimits) -> Self {
        self.context.set_limits(limits);
        self
    }

    /// Cancels the query from another thread (`nmlt:NMLT0008`).
    #[must_use]
    pub fn cancellation(mut self, token: CancellationToken) -> Self {
        self.context.set_cancellation(Some(token));
        self
    }

    /// The documents and texts that the query can read. By default, none are
    /// available.
    #[must_use]
    pub fn resources(mut self, resources: Arc<Resources>) -> Self {
        self.context.set_resources(resources);
        self
    }

    /// Answers the calls of the functions that
    /// [`QueryBuilder::declare_function`] declared. Without this, they are the error
    /// `err:XPDY0002`.
    ///
    /// The host is shared, as a query has a thread of its own for its stack, and
    /// functions in its result can be called later. An error of the host ends the
    /// query, unless it catches it; code, message and
    /// [source](nimloth_xdm::Error::with_source) are unchanged.
    #[must_use]
    pub fn functions(mut self, host: SharedFunctionHost) -> Self {
        self.context.set_functions(Some(host));
        self
    }

    /// Receives the values and labels of `fn:trace`.
    #[must_use]
    pub fn trace(mut self, handler: impl Fn(&Sequence, Option<&str>) + Send + Sync + 'static) -> Self {
        self.context.set_trace(Some(Arc::new(handler)));
        self
    }

    /// Sets the time of `fn:current-dateTime`.
    #[must_use]
    pub fn current_date_time(mut self, value: DateTime) -> Self {
        self.context.set_current_date_time(Some(value));
        self
    }

    /// Never reads the system clock: `fn:current-dateTime` and the functions like
    /// it are the error `err:XPDY0002`, unless
    /// [`current_date_time`](Self::current_date_time) sets the time afterwards.
    #[must_use]
    pub fn without_clock(mut self) -> Self {
        self.context.set_clock(Some(nimloth_functions::Clock::absent()));
        self
    }

    /// Sets the implicit time zone in minutes.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if it is not between -840 and 840.
    pub fn implicit_timezone(mut self, minutes: i16) -> Result<Self> {
        self.context.set_implicit_timezone(minutes)?;
        Ok(self)
    }

    /// Sets the context item. One that the prolog declares without
    /// `external` takes precedence.
    #[must_use]
    pub fn context_item(mut self, item: Option<Item>) -> Self {
        self.context_item = item;
        self
    }

    /// Queries a document or another node: it becomes the context item.
    #[must_use]
    pub fn source(self, node: Node) -> Self {
        self.context_item(Some(Item::Node(node)))
    }

    /// Sets an external variable. It must have the declared type
    /// (`XPTY0004`); only untyped atomic values are converted to it. Variables
    /// that the query does not declare are ignored.
    #[must_use]
    pub fn variable(mut self, name: QName, value: Sequence) -> Self {
        self.variables.insert(name, value);
        self
    }

    /// Limits the stack for functions that call each other.
    #[must_use]
    pub fn max_stack_bytes(mut self, bytes: usize) -> Self {
        self.max_stack_bytes = bytes;
        self
    }

    /// Runs the query.
    ///
    /// # Errors
    ///
    /// Dynamic errors and type errors.
    pub fn run(&self) -> Result<Outcome> {
        let (value, steps) = with_stack(self.max_stack_bytes, |stack| self.run_here(stack))??;
        let mut output = self.query.program.output.clone();
        output.max_length = output.max_length.min(self.context.limits().max_string_length);
        Ok(Outcome { value, steps, output })
    }

    fn run_here(&self, stack: usize) -> Result<(Sequence, u64)> {
        let mut xpath = ProgramContext::new(&self.context)?;
        xpath.guard = StackGuard::new(stack);
        let rt = Runtime::new(Setup {
            program: Arc::clone(&self.query.program),
            xpath,
            variables: self.variables.iter().map(|(name, value)| (name.clone(), value.clone().detached())).collect(),
            context_item: self.context_item.clone().map(Item::detached),
            loader: Arc::clone(&self.query.loader),
        });
        rt.check_given()?;
        let value = rt.body().and_then(|value| rt.export(value)).map_err(Error::out_of_global)?;
        Ok((value, rt.budget().spent()))
    }
}

/// The result of a query.
#[derive(Clone, Debug)]
pub struct Outcome {
    value: Sequence,
    steps: u64,
    output: OutputParams,
}

impl Outcome {
    /// The value.
    pub fn value(&self) -> &Sequence {
        &self.value
    }

    /// The value, without the rest.
    pub fn into_value(self) -> Sequence {
        self.value
    }

    /// The steps that it took (see [`WorkBudget`]).
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// The serialization parameters that the prolog declares.
    pub fn output_params(&self) -> &OutputParams {
        &self.output
    }

    /// The serialized value as text.
    ///
    /// # Errors
    ///
    /// Serialization errors such as `SENR0001`.
    pub fn serialize(&self) -> Result<String> {
        serialize_sequence(self.value.as_slice(), &self.output)
    }

    /// The serialized value in its encoding.
    ///
    /// # Errors
    ///
    /// Serialization errors such as `SESU0007` for unknown encodings.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        serialize_to_bytes(self.value.as_slice(), &self.output)
    }
}
