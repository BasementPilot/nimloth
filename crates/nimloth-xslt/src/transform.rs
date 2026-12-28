//! The programming interface: compiling stylesheets and running them.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use nimloth_functions::{FunctionDefinition, FunctionLibrary, FunctionSignature, Resources, SharedFunctionHost};
use nimloth_xdm::atomic::DateTime;
use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::stack::{PROGRAM_STACK, StackGuard, with_stack};
use nimloth_xdm::{
    CancellationToken, Document, Error, Item, NimlothCode, Node, NodeKind, QName, Result, Sequence, WorkBudget,
    XmlVersion,
};
use nimloth_xml::ParseOptions;
use nimloth_xpath::{DynamicContext, EvaluationLimits, Focus, PreparedContext, ProgramContext, StaticContext};

use crate::compile::packages::check_executable;
use crate::compile::{Available, Shared};
use crate::function::TransformFunction;
use crate::ir::{Mode, Program, Usage, Visibility};
use crate::loader::document_element;
use crate::output::{Destination, OutputChange, ResultOpener, ResultTree, Target};
use crate::profile::Profile;
use crate::run::tree::Out;
use crate::run::{Cx, Dynamic, MessageRecord, Passed, PreparedDocuments, Runtime, Setup};
use crate::space::{Counterparts, counterpart};
use crate::tree::XSL;

/// How much of a streamed document is kept for a second pass, in bytes.
pub(crate) const REMEMBERED: usize = 8 << 20;

/// A compiled stylesheet. Cloning is cheap.
#[derive(Clone)]
pub struct Stylesheet {
    program: Arc<Program>,
    main: usize,
    warnings: Arc<[String]>,
    /// For `fn:transform` with the same packages and schemas.
    transformer: Arc<TransformFunction>,
}

impl std::fmt::Debug for Stylesheet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stylesheet").field("templates", &self.program.templates.len()).finish()
    }
}

impl Stylesheet {
    /// Starts compiling a stylesheet that needs other resources. Errors have lines if the document is
    /// parsed with [`ParseOptions::line_numbers`].
    pub fn builder() -> StylesheetBuilder {
        StylesheetBuilder::default()
    }

    /// Compiles a stylesheet given as text.
    ///
    /// # Errors
    ///
    /// Parse errors and static errors.
    pub fn parse(text: &str) -> Result<Stylesheet> {
        Self::builder().compile(&nimloth_xml::parse_str(text, &ParseOptions::default().line_numbers(true))?.root())
    }

    /// Compiles a stylesheet from a file. Modules that it includes or imports are read from the file
    /// system as well, but never from the network. Errors name the file and the line.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0004` if the file cannot be read, parse errors and static errors.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Stylesheet> {
        let document = nimloth_xml::parse_file(path.as_ref(), &ParseOptions::default().line_numbers(true))?;
        let mut resources = Resources::new();
        resources.allow_file_access(true);
        Self::builder().resources(Arc::new(resources)).compile(&document.root())
    }

    /// What is suspicious about the stylesheet, but not an error.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

/// Compiles a [`Stylesheet`].
#[derive(Clone, Debug, Default)]
pub struct StylesheetBuilder {
    resources: Arc<Resources>,
    parameters: HashMap<QName, Sequence>,
    packages: Vec<Node>,
    schemas: Vec<Document>,
    max_steps: Option<u64>,
    cancellation: Option<CancellationToken>,
    base_uri: Option<String>,
    xml_version: XmlVersion,
    unescaped_output: bool,
    check_streamability: bool,
    functions: FunctionLibrary,
    /// Whether the streaming feature is claimed, if the host says so.
    pub(crate) streaming: Option<bool>,
    pub(crate) lowest_packages: bool,
    /// Where all errors go, if they are wanted.
    problems: Option<Arc<Mutex<Vec<Error>>>>,
}

impl StylesheetBuilder {
    /// Where modules, schemas and documents for static expressions come
    /// from. By default, none are available.
    #[must_use]
    pub fn resources(mut self, resources: Arc<Resources>) -> Self {
        self.resources = resources;
        self
    }

    /// Sets a static parameter.
    #[must_use]
    pub fn parameter(mut self, name: QName, value: Sequence) -> Self {
        self.parameters.insert(name, value);
        self
    }

    /// Adds an extension function that is written in Rust. Expressions in all
    /// packages can call it, also static ones and those of `xsl:evaluate`, and
    /// `function-available` finds it.
    ///
    /// The name needs a namespace that XSLT does not reserve. `parameters` and
    /// `result` are types as in expressions, such as `xs:string?` or `element()*`;
    /// the types of schemas are not known here. Arguments are converted to the types
    /// as for every function, and the result is checked. The function must give the
    /// same result for the same arguments: it may be called more or less often, and
    /// in another order, than the stylesheet suggests.
    ///
    /// An `xsl:function` with the same name and as many parameters takes precedence,
    /// unless it has `override-extension-function="no"`. So a stylesheet can have
    /// something for processors without the function.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if the name has no namespace or a reserved one, or if the
    /// builder already has such a function; those of a type, such as `XPST0003` and
    /// `XPST0051`.
    pub fn function(
        mut self,
        name: QName,
        parameters: &[&str],
        result: &str,
        function: impl Fn(&[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
    ) -> Result<Self> {
        let signature = extension(name, parameters, result)?;
        self.functions.register(FunctionDefinition::closure(signature, function))?;
        Ok(self)
    }

    /// Declares an extension function that every transformation answers itself, with
    /// the [host](nimloth_functions::FunctionHost) given to [`Transformation::functions`]. Static
    /// expressions can ask whether it is there, but not call it. All else is as for
    /// [`function`](Self::function).
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use nimloth_functions::FunctionCall;
    /// use nimloth_xdm::{AtomicValue, QName};
    /// use nimloth_xslt::{Stylesheet, Transformation};
    ///
    /// let module = nimloth_xml::parse_str(
    ///     "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'
    ///          xmlns:db='urn:example:db' exclude-result-prefixes='db'>
    ///        <xsl:output omit-xml-declaration='yes'/>
    ///        <xsl:template name='xsl:initial-template'>
    ///          <to><xsl:value-of select='db:customer()'/></to>
    ///        </xsl:template>
    ///      </xsl:stylesheet>",
    ///     &Default::default(),
    /// )?;
    /// let stylesheet = Stylesheet::builder()
    ///     .declare_function(QName::new(Some("urn:example:db"), "customer"), &[], "xs:string")?
    ///     .compile(&module.root())?;
    ///
    /// for customer in ["Ada", "Grace"] {
    ///     let host = move |_: &FunctionCall<'_>| Ok(AtomicValue::from(customer).into());
    ///     let results = Transformation::new(&stylesheet).functions(Arc::new(host)).run().into_result()?;
    ///     assert_eq!(results.principal().serialize()?, format!("<to>{customer}</to>"));
    /// }
    /// # Ok::<(), nimloth_xdm::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Those of [`function`](Self::function).
    pub fn declare_function(mut self, name: QName, parameters: &[&str], result: &str) -> Result<Self> {
        self.functions.declare(extension(name, parameters, result)?)?;
        Ok(self)
    }

    /// Adds a package that `xsl:use-package` can refer to. The node is its
    /// document or element.
    #[must_use]
    pub fn package(mut self, package: Node) -> Self {
        self.packages.push(package);
        self
    }

    /// Adds a schema document for `xsl:import-schema` without
    /// `schema-location`.
    #[must_use]
    pub fn schema(mut self, document: &Node) -> Self {
        self.schemas.push(document.document().clone());
        self
    }

    /// The base URI of the stylesheet, if its nodes have none.
    #[must_use]
    pub fn base_uri(mut self, uri: &str) -> Self {
        self.base_uri = Some(uri.to_owned());
        self
    }

    /// Sets the version of XML that the stylesheet follows, XML 1.0 by default (see
    /// [`nimloth_xpath::StaticContext::set_xml_version`]). Documents have a version of their
    /// own, and so does the output.
    #[must_use]
    pub fn xml_version(mut self, version: XmlVersion) -> Self {
        self.xml_version = version;
        self
    }

    /// Whether the attribute `disable-output-escaping` has an effect (XSLT 3.0
    /// §26.2). By default it is ignored, with a warning: the results then are
    /// always well-formed, but stylesheets written for other processors may
    /// rely on it.
    ///
    /// The text is marked in the result tree, and all output methods for markup
    /// write it as it is, also in copies (`nimloth_xml::serialize_node` does not). Other uses see normal text.
    /// Transformations by `fn:transform` ignore the attribute.
    ///
    /// ```
    /// use nimloth_xslt::{Stylesheet, Transformation};
    ///
    /// let module = nimloth_xml::parse_str(
    ///     "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
    ///        <xsl:output omit-xml-declaration='yes'/>
    ///        <xsl:template name='xsl:initial-template'>
    ///          <a>&lt;<xsl:text disable-output-escaping='yes'>&lt;br></xsl:text></a>
    ///        </xsl:template>
    ///      </xsl:stylesheet>",
    ///     &Default::default(),
    /// )?;
    /// let stylesheet = Stylesheet::builder().allow_unescaped_output(true).compile(&module.root())?;
    /// let results = Transformation::new(&stylesheet).run().into_result()?;
    /// assert_eq!(results.principal().to_bytes()?, b"<a>&lt;<br></a>");
    /// # Ok::<(), nimloth_xdm::Error>(())
    /// ```
    #[must_use]
    pub fn allow_unescaped_output(mut self, allow: bool) -> Self {
        self.unescaped_output = allow;
        self
    }

    /// Whether template rules, functions, accumulators and other constructs
    /// that are declared to be streamable must follow the rules for it in
    /// section 19 of XSLT 3.0. If they do not, compiling fails with the error
    /// `XTSE3430`. The default is `false`.
    ///
    /// This is for stylesheets that other processors are to run, and to be sure that documents
    /// are streamed. Without it, they are read into memory if something is not
    /// streamable, and the result is the same.
    ///
    /// With this option, Nimloth has the streaming feature (§27.5), and
    /// `system-property('xsl:supports-streaming')` is `yes`, see
    /// [`StylesheetBuilder::claim_streaming`].
    ///
    /// ```
    /// use nimloth_xslt::Stylesheet;
    ///
    /// let module = nimloth_xml::parse_str(
    ///     "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'
    ///          expand-text='yes'>
    ///        <xsl:mode streamable='yes'/>
    ///        <xsl:template match='/'>{sum(//price)} {max(//price)}</xsl:template>
    ///      </xsl:stylesheet>",
    ///     &Default::default(),
    /// )?;
    /// assert!(Stylesheet::builder().compile(&module.root()).is_ok());
    /// let result = Stylesheet::builder().check_streamability(true).compile(&module.root());
    /// assert!(result.is_err_and(|e| e.is("XTSE3430")));
    /// # Ok::<(), nimloth_xdm::Error>(())
    /// ```
    #[must_use]
    pub fn check_streamability(mut self, check: bool) -> Self {
        self.check_streamability = check;
        self
    }

    /// Whether `system-property('xsl:supports-streaming')` is `yes`. By default
    /// it is if [`StylesheetBuilder::check_streamability`] is asked for. A host
    /// that only has documents in memory should say `false`.
    #[must_use]
    pub fn claim_streaming(mut self, claim: bool) -> Self {
        self.streaming = Some(claim);
        self
    }

    /// Whether `xsl:use-package` gets the lowest of several versions of a
    /// package that it permits, which the specification leaves to processors
    /// (XSLT 3.0 §3.5.2). By default it gets the highest one.
    #[must_use]
    pub fn prefer_lowest_package_versions(mut self, lowest: bool) -> Self {
        self.lowest_packages = lowest;
        self
    }

    /// Follows XML 1.1 if an expression that does so needs the program.
    pub(crate) fn called_with(mut self, version: XmlVersion) -> Self {
        self.xml_version = self.xml_version.max(version);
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

    /// Compiles a stylesheet, package or simplified stylesheet. The node is
    /// its document or its outermost element, which can be part of another
    /// document.
    ///
    /// # Errors
    ///
    /// Static errors (`XTSE*`, `XPST*`), and type errors that are certain.
    pub fn compile(self, stylesheet: &Node) -> Result<Stylesheet> {
        self.compile_counting(stylesheet).0
    }

    /// All errors that can be found in the stylesheet at once, for editors. Type errors that would only be
    /// raised when the expression is evaluated are among them, with a category other than
    /// [`ErrorCategory::Static`](nimloth_xdm::ErrorCategory::Static).
    ///
    /// [`Error::origin`] has the module, the line of the element, and the expression. The list is empty exactly
    /// if [`StylesheetBuilder::compile`] succeeds and there are no such type errors. Where the structure is wrong
    /// at the top level, only the first error is found.
    ///
    /// ```
    /// use nimloth_xslt::Stylesheet;
    ///
    /// let text = "<x:transform version='3.0' xmlns:x='http://www.w3.org/1999/XSL/Transform'><x:template match='a'>
    ///     <x:value-of select='$a'/><x:copy-of select='1 +'/></x:template></x:transform>";
    /// let document = nimloth_xml::parse_document(text.as_bytes(), &nimloth_xml::ParseOptions::default())?;
    /// let errors = Stylesheet::builder().check(&document.root());
    /// assert_eq!(errors.len(), 2);
    /// assert!(errors[0].is("XPST0008") && errors[1].is("XPST0003"));
    /// # Ok::<(), nimloth_xdm::Error>(())
    /// ```
    pub fn check(mut self, stylesheet: &Node) -> Vec<Error> {
        let problems = Arc::new(Mutex::new(Vec::new()));
        self.problems = Some(Arc::clone(&problems));
        let result = self.compile(stylesheet);
        let mut all = std::mem::take(&mut *problems.lock().unwrap_or_else(PoisonError::into_inner));
        all.extend(result.err());
        let mut known = std::collections::HashSet::new();
        all.retain(|e| known.insert((e.to_string(), e.origin().and_then(|o| o.expression.clone()))));
        all
    }

    /// Also gives the steps that it took.
    pub(crate) fn compile_counting(self, stylesheet: &Node) -> (Result<Stylesheet>, u64) {
        match self.compile_on_stack(stylesheet) {
            Ok(result) => result,
            Err(e) => (Err(e), 0),
        }
    }

    fn compile_on_stack(self, stylesheet: &Node) -> Result<(Result<Stylesheet>, u64)> {
        let element = if stylesheet.kind() == NodeKind::Element {
            stylesheet.clone()
        } else {
            document_element(stylesheet).ok_or_else(|| Error::new("XTSE0150", "there is no stylesheet"))?
        };
        with_stack(PROGRAM_STACK, move |stack| {
            let budget =
                WorkBudget::new(self.max_steps.unwrap_or(u64::MAX)).with_cancellation(self.cancellation.clone());
            let result = self.compile_here(&element, stack, &budget);
            (result, budget.spent())
        })
    }

    fn transformer(&self) -> TransformFunction {
        TransformFunction::of(Self {
            packages: self.packages.clone(),
            schemas: self.schemas.clone(),
            xml_version: self.xml_version,
            lowest_packages: self.lowest_packages,
            functions: self.functions.clone(),
            ..Self::default()
        })
    }

    /// The packages with their names and versions.
    pub(crate) fn available(&self) -> Vec<Available> {
        let mut available = Vec::new();
        for package in &self.packages {
            let element = match package.kind() {
                NodeKind::Element => package.clone(),
                _ => match document_element(package) {
                    Some(element) => element,
                    None => continue,
                },
            };
            let attribute = |name: &str| {
                element.attribute(None, name).map(|a| a.string_value().trim_matches(is_xml_whitespace).to_owned())
            };
            if let Some(name) = attribute("name") {
                let version = attribute("package-version").unwrap_or_else(|| "1".to_owned());
                available.push(Available { name, version, element });
            }
        }
        available
    }

    fn compile_here(&self, element: &Node, stack: usize, budget: &WorkBudget) -> Result<Stylesheet> {
        let available = self.available();
        // Static expressions can call fn:transform.
        let mut resources = (*self.resources).clone();
        if resources.transformer().is_none() {
            resources.set_transformer(Some(Arc::new(self.transformer())));
        }
        let mut shared = Shared {
            program: Program { extensions: Arc::new(self.functions.clone()), ..Program::default() },
            resources: &resources,
            parameters: &self.parameters,
            available: &available,
            schemas: &self.schemas,
            budget,
            base: self.base_uri.as_deref(),
            xml_version: self.xml_version,
            unescaped_output: self.unescaped_output,
            check_streamability: self.check_streamability,
            streaming: self.streaming.unwrap_or(self.check_streamability),
            lowest_packages: self.lowest_packages,
            guard: StackGuard::new(stack),
            warnings: Vec::new(),
            missing_schemas: Vec::new(),
            size: Default::default(),
            open: Vec::new(),
            compiled: HashSet::new(),
            repeated: 0,
            precedence: 0,
            order: 0,
            problems: self.problems.as_ref().map(|_| Vec::new()),
            failed: false,
        };
        let main = crate::compile::compile(&mut shared, element);
        let found = shared.problems.take().unwrap_or_default();
        // One of them stands for all: `check` gives every error once.
        let failure = found.last().filter(|_| shared.failed).cloned();
        if let Some(all) = &self.problems {
            *all.lock().unwrap_or_else(PoisonError::into_inner) = found;
        }
        let main = main.map_err(|e| with_missing_schemas(e, &shared.missing_schemas))?;
        if let Some(failure) = failure {
            return Err(failure);
        }
        shared.program.uses_size = shared.size.here;
        if let Some(package) = shared.program.packages.get(main) {
            check_executable(package)?;
            // Parameters of used packages are public in those that use them (§9.5).
            for (symbol, _) in package.variables.values() {
                let index = shared.program.global_symbols.get(*symbol).copied().unwrap_or(usize::MAX);
                if let Some(global) = shared.program.globals.get_mut(index) {
                    global.is_open = global.is_param;
                }
            }
        }
        Ok(Stylesheet {
            program: Arc::new(shared.program),
            main,
            warnings: shared.warnings.into(),
            transformer: Arc::new(self.transformer()),
        })
    }
}

/// Says which schemas were not found: what refers to them is an error then, not that they are not there (§3.15).
fn with_missing_schemas(e: Error, missing: &[String]) -> Error {
    if missing.is_empty() || crate::loader::is_limit(&e) {
        return e;
    }
    let message = format!("{} (there is no schema at {})", e.message(), missing.join(", "));
    let changed = Error::custom(e.code().clone(), message);
    match e.origin() {
        Some(origin) => changed.with_origin(&Arc::new(origin.clone())),
        None => changed,
    }
}

/// The signature of an extension function.
fn extension(name: QName, parameters: &[&str], result: &str) -> Result<FunctionSignature> {
    if name.namespace().is_some_and(|n| crate::compile::RESERVED.contains(&n)) {
        let message = format!("the namespace of the function '{}' is reserved", name.lexical());
        return Err(Error::nimloth(NimlothCode::InvalidArgument, message));
    }
    PreparedContext::new(StaticContext::new()).signature(name, parameters, result)
}

/// Where a transformation starts (§2.3).
#[derive(Clone, Debug, Default)]
enum Start {
    /// With `xsl:initial-template` if there is no source.
    #[default]
    Default,
    Mode(Option<QName>),
    Template(QName),
    Function(QName, Vec<Sequence>),
}

/// A transformation to be run.
#[derive(Clone)]
pub struct Transformation<'s> {
    stylesheet: &'s Stylesheet,
    context: DynamicContext,
    start: Start,
    selection: Option<Sequence>,
    global_item: Option<Item>,
    /// The URI of the source, if it is still to be read.
    source_uri: Option<String>,
    destination: Option<Arc<ResultOpener>>,
    text_results: bool,
    part_size: usize,
    remembered: usize,
    parameters: HashMap<QName, Sequence>,
    passed: Vec<(QName, Sequence)>,
    tunnel: HashMap<QName, Sequence>,
    output_uri: Option<String>,
    build_tree: Option<bool>,
    build_trees: Option<bool>,
    /// Whether the value of an initial function becomes a tree, if the
    /// stylesheet does not say otherwise.
    function_trees: bool,
    output_change: Option<OutputChange>,
    html_version: Option<String>,
    evaluate_enabled: bool,
    assertions: bool,
    silent: bool,
    strict_variables: bool,
    max_stack_bytes: usize,
    profile: bool,
}

impl std::fmt::Debug for Transformation<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Transformation").field("start", &self.start).finish()
    }
}

impl<'s> Transformation<'s> {
    /// A transformation with the default settings: no resources, no limits,
    /// and `xsl:assert` is ignored.
    pub fn new(stylesheet: &'s Stylesheet) -> Self {
        Self {
            stylesheet,
            context: DynamicContext::new(),
            start: Start::Default,
            selection: None,
            global_item: None,
            source_uri: None,
            destination: None,
            text_results: false,
            part_size: 1024,
            remembered: REMEMBERED,
            parameters: HashMap::new(),
            passed: Vec::new(),
            tunnel: HashMap::new(),
            output_uri: None,
            build_tree: None,
            build_trees: None,
            function_trees: false,
            output_change: None,
            html_version: None,
            evaluate_enabled: true,
            assertions: false,
            silent: false,
            strict_variables: false,
            max_stack_bytes: PROGRAM_STACK,
            profile: false,
        }
    }

    /// Replaces the limits, resources and all else that expressions have.
    pub(crate) fn context(mut self, context: DynamicContext) -> Self {
        self.context = context;
        self
    }

    /// Whether all results become trees, or none.
    pub(crate) fn build_trees(mut self, build: bool) -> Self {
        self.build_trees = Some(build);
        self
    }

    /// Lets the value of an initial function become a tree.
    pub(crate) fn function_trees(mut self) -> Self {
        self.function_trees = true;
        self
    }

    /// Serialization parameters for the principal result.
    pub(crate) fn output_change(mut self, change: OutputChange) -> Self {
        self.output_change = Some(change);
        self
    }

    /// Limits the resources that the transformation may use. The limit of
    /// the stack does not count here (see
    /// [`Transformation::max_stack_bytes`]).
    #[must_use]
    pub fn limits(mut self, limits: EvaluationLimits) -> Self {
        self.context.set_limits(limits);
        self
    }

    /// Cancels the transformation from another thread (`nmlt:NMLT0008`).
    #[must_use]
    pub fn cancellation(mut self, token: CancellationToken) -> Self {
        self.context.set_cancellation(Some(token));
        self
    }

    /// The documents and texts that the stylesheet can read. By default,
    /// none are available.
    #[must_use]
    pub fn resources(mut self, resources: Arc<Resources>) -> Self {
        self.context.set_resources(resources);
        self
    }

    /// Answers the calls of the functions that
    /// [`StylesheetBuilder::declare_function`] declared. Without this, they are the
    /// error `err:XPDY0002`.
    ///
    /// The host is shared, as a transformation has a thread of its own for its
    /// stack, and functions in its result can be called later. An error of the host
    /// ends the transformation, unless `xsl:try` catches it; code, message and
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

    /// Transforms a document: it becomes the initial match selection and
    /// the global context item.
    #[must_use]
    pub fn source(mut self, node: Node) -> Self {
        self.global_item = Some(Item::Node(node.clone()));
        self.selection(Sequence::one(Item::Node(node)))
    }

    /// Transforms the document at an absolute URI of the
    /// [resources](Self::resources), for example one of
    /// [`Resources::add_reader`].
    ///
    /// If the initial mode is declared to be streamable, the document is
    /// processed while it is read, so that it can be larger than the memory
    /// (see [`Outcome::streamed_documents`]). There is no global context item
    /// then. Otherwise this is the same as [`Transformation::source`].
    #[must_use]
    pub fn source_uri(mut self, uri: &str) -> Self {
        self.source_uri = Some(uri.to_owned());
        self.selection = None;
        self.global_item = None;
        self
    }

    /// Sets the initial match selection. It replaces a [source](Self::source_uri).
    #[must_use]
    pub fn selection(mut self, items: Sequence) -> Self {
        self.source_uri = None;
        self.selection = Some(items);
        self
    }

    /// Sets the global context item.
    #[must_use]
    pub fn global_context_item(mut self, item: Option<Item>) -> Self {
        self.global_item = item;
        self
    }

    /// Starts with a mode instead of the default mode.
    #[must_use]
    pub fn initial_mode(mut self, name: Option<QName>) -> Self {
        self.start = Start::Mode(name);
        self
    }

    /// Starts with a named template.
    #[must_use]
    pub fn initial_template(mut self, name: QName) -> Self {
        self.start = Start::Template(name);
        self
    }

    /// Starts with a function of the stylesheet. The principal result is
    /// the value that it returns.
    #[must_use]
    pub fn initial_function(mut self, name: QName, arguments: Vec<Sequence>) -> Self {
        self.start = Start::Function(name, arguments);
        self
    }

    /// Sets a stylesheet parameter. If the stylesheet has none with this name, that is
    /// a [warning](Outcome::warnings).
    #[must_use]
    pub fn parameter(mut self, name: QName, value: Sequence) -> Self {
        self.parameters.insert(name, value);
        self
    }

    /// Passes a parameter to the initial template, or to the template rules
    /// for the initial match selection.
    #[must_use]
    pub fn template_parameter(mut self, name: QName, value: Sequence, tunnel: bool) -> Self {
        if tunnel {
            self.tunnel.insert(name, value);
        } else {
            self.passed.retain(|(known, _)| *known != name);
            self.passed.push((name, value));
        }
        self
    }

    /// Sets the version of HTML for results where the stylesheet does not say
    /// it, 5 by default: for example `4.01`. A version that the method `html`
    /// does not know is an error when a result is written with it (`SESU0013`).
    #[must_use]
    pub fn default_html_version(mut self, version: &str) -> Self {
        self.html_version = Some(version.to_owned());
        self
    }

    /// Writes the results in their encoding to where `open` says for their URIs;
    /// that of the principal result is the one of
    /// [`output_uri`](Self::output_uri). [`ResultTree::is_written`] is true for
    /// them afterwards, and they are not in memory.
    ///
    /// They are written while they are constructed, so that they can be larger
    /// than the memory. For the method `json` that applies to the maps and arrays
    /// that `xsl:map` and constructors in expressions make for the result. Results
    /// with validation and of instructions within `xsl:try` are written when
    /// they are complete.
    ///
    /// If the transformation fails, a part of the results may have been written.
    #[must_use]
    pub fn write_results(
        mut self,
        open: impl Fn(Option<&str>) -> std::io::Result<Box<dyn std::io::Write>> + Send + Sync + 'static,
    ) -> Self {
        self.destination = Some(Arc::new(open));
        self
    }

    /// Whether results are only wanted as text: [`ResultTree::serialize`] and
    /// [`ResultTree::to_bytes`] give it, and there are no trees. `false` by default. Then results are
    /// serialized while they are constructed, which is faster and needs less memory. Errors of
    /// serialization are errors of the transformation.
    ///
    /// Without effect together with [`write_results`](Self::write_results).
    ///
    /// ```
    /// use nimloth_xslt::{Stylesheet, Transformation};
    ///
    /// let sheet = Stylesheet::parse(
    ///     "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
    ///        <xsl:output method='html' indent='no'/>
    ///        <xsl:template name='xsl:initial-template'><p>a<br/>b</p></xsl:template>
    ///      </xsl:stylesheet>",
    /// )?;
    /// let results = Transformation::new(&sheet).text_results(true).run().into_result()?;
    /// assert_eq!(results.principal().serialize()?, "<p>a<br>b</p>");
    /// assert!(results.principal().document().is_none());
    /// # Ok::<(), nimloth_xdm::Error>(())
    /// ```
    #[must_use]
    pub fn text_results(mut self, only_text: bool) -> Self {
        self.text_results = only_text;
        self
    }

    /// How many nodes or items of a result are in memory, at least, before
    /// [`write_results`](Self::write_results) writes them; 1024 by default.
    #[must_use]
    pub fn result_part_size(mut self, nodes: usize) -> Self {
        self.part_size = nodes;
        self
    }

    /// How much of a streamed document is in memory, in bytes, where several branches of
    /// `xsl:fork` or entries of a map need the same content and cannot share one pass through it; 8 MiB
    /// by default. If there is more, it is read again from where it comes from. A 64th of it is the
    /// number of nodes that the result of a branch can have in memory until it is its turn; if it has
    /// more, the branch is executed again later. Neither is possible for
    /// [`Resources::add_reader_once`](nimloth_functions::Resources::add_reader_once).
    #[must_use]
    pub fn remembered_part_size(mut self, bytes: usize) -> Self {
        self.remembered = bytes;
        self
    }

    /// Sets the URI of the principal result; the URIs of others are
    /// relative to it.
    #[must_use]
    pub fn output_uri(mut self, uri: &str) -> Self {
        self.output_uri = Some(uri.to_owned());
        self
    }

    /// Whether the principal result becomes a tree, regardless of what the
    /// stylesheet says.
    #[must_use]
    pub fn build_tree(mut self, build: bool) -> Self {
        self.build_tree = Some(build);
        self
    }

    /// Whether `xsl:evaluate` is permitted (the default).
    #[must_use]
    pub fn allow_evaluate(mut self, allow: bool) -> Self {
        self.evaluate_enabled = allow;
        self
    }

    /// Whether `xsl:assert` is executed. By default it is not (§23.2).
    #[must_use]
    pub fn assertions(mut self, enabled: bool) -> Self {
        self.assertions = enabled;
        self
    }

    /// Whether functions that leave the transformation keep their messages to themselves.
    #[must_use]
    pub(crate) fn silent(mut self, silent: bool) -> Self {
        self.silent = silent;
        self
    }

    /// Whether an error in the value of a global variable is one of the transformation also where only a pattern uses
    /// the variable. By default, the pattern does not match then (§5.5.4).
    #[doc(hidden)]
    #[must_use]
    pub fn strict_variables(mut self, strict: bool) -> Self {
        self.strict_variables = strict;
        self
    }

    /// Limits the stack for templates and functions that call each other.
    #[must_use]
    pub fn max_stack_bytes(mut self, bytes: usize) -> Self {
        self.max_stack_bytes = bytes;
        self
    }

    /// Measures what templates, functions, variables and expressions take, for
    /// [`Outcome::profile`]. By default, that does not happen, as it makes the transformation slower.
    ///
    /// ```
    /// use nimloth_xslt::{ProfileKind, Stylesheet, Transformation};
    ///
    /// let sheet = Stylesheet::parse(
    ///     "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
    ///        <xsl:template name='xsl:initial-template'>
    ///          <xsl:for-each select='1 to 3'><xsl:value-of select='sum(1 to 10000)'/></xsl:for-each>
    ///        </xsl:template>
    ///      </xsl:stylesheet>",
    /// )?;
    /// let outcome = Transformation::new(&sheet).profile(true).run();
    /// let profile = outcome.profile().unwrap();
    /// let sum = profile.entries().iter().find(|e| e.text() == "sum(1 to 10000)").unwrap();
    /// assert_eq!((sum.kind(), sum.calls(), sum.line()), (ProfileKind::Expression, 3, Some(3)));
    /// println!("{profile}");
    /// # Ok::<(), nimloth_xdm::Error>(())
    /// ```
    #[must_use]
    pub fn profile(mut self, profile: bool) -> Self {
        self.profile = profile;
        self
    }

    /// Runs the transformation.
    pub fn run(&self) -> Outcome {
        let outcome = with_stack(self.max_stack_bytes, |stack| self.run_here(stack));
        outcome.unwrap_or_else(Outcome::failed)
    }

    /// Where the results go.
    fn target(&self) -> Option<Target> {
        match &self.destination {
            Some(open) => Some(Target::Open(Arc::clone(open))),
            None => self.text_results.then(|| Target::Text(Rc::default())),
        }
    }

    fn run_here(&self, stack: usize) -> Outcome {
        let mut xpath = match ProgramContext::new(&self.context) {
            Ok(xpath) => xpath,
            Err(e) => return Outcome::failed(e),
        };
        xpath.guard = StackGuard::new(stack);
        let rt = Runtime::new(Setup {
            program: Arc::clone(&self.stylesheet.program),
            main: self.stylesheet.main,
            xpath,
            parameters: self.parameters.iter().map(|(name, value)| (name.clone(), value.clone().detached())).collect(),
            output_base: self.output_uri.clone(),
            evaluate_enabled: self.evaluate_enabled,
            assertions: self.assertions,
            silent: self.silent,
            strict_variables: self.strict_variables,
            build_trees: self.build_trees,
            html_version: self.html_version.clone(),
            output_change: self.output_change.clone(),
            destination: self.target().map(|target| Destination { target, size: self.part_size }),
            remembered: self.remembered,
            transformer: Arc::clone(&self.stylesheet.transformer),
            documents: PreparedDocuments::default(),
            profile: self.profile,
        });
        rt.warn_of_unknown_parameters();
        let result = self.execute(&rt).map_err(Error::out_of_global);
        let messages = rt.messages.borrow_mut().drain(..).map(Message::from).collect();
        let warnings = rt.warnings.borrow_mut().drain(..).collect();
        let streamed = rt.streamed.get();
        let profile = rt.profile.as_ref().map(|recorder| recorder.profile(&rt.program.places));
        Outcome { result, messages, warnings, steps: rt.budget().spent(), streamed, profile }
    }

    /// An item of the source, without the whitespace that the stylesheet
    /// does not want.
    /// `trees` are those that it had to look through for other nodes of the same selection.
    fn prepared(
        &self,
        rt: &Rc<Runtime>,
        item: &Item,
        trees: Option<&mut HashMap<(u64, u32, u32), Counterparts>>,
    ) -> Result<Option<Item>> {
        let Item::Node(node) = item else { return Ok(Some(item.clone())) };
        if node.is_streamed() {
            return Ok(Some(item.clone()));
        }
        let root = node.root();
        if let Some(uri) = root.document_uri() {
            rt.read.borrow_mut().insert(uri.to_owned());
        }
        if !matches!(root.kind(), NodeKind::Document | NodeKind::Element) {
            return Ok(Some(item.clone()));
        }
        let stripped = rt.strip(root.clone(), rt.main)?;
        if stripped == root {
            return Ok(Some(item.clone()));
        }
        let Some(trees) = trees.filter(|_| *node != root) else {
            return Ok(counterpart(node, &stripped).map(Item::Node));
        };
        let tree = match trees.entry(root.identity()) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(new) => new.insert(Counterparts::new(&root, &stripped, rt.budget())?),
        };
        Ok(tree.get(node).map(Item::Node))
    }

    fn execute(&self, rt: &Rc<Runtime>) -> Result<Results> {
        let Some(uri) = &self.source_uri else {
            let global_item = self.global_item.clone().map(Item::detached);
            let selection = self.selection.clone().map(Sequence::detached);
            return self.execute_with(rt, global_item.as_ref(), selection.as_ref());
        };
        rt.read.borrow_mut().insert(uri.clone());
        let options = rt.xpath.resources.source_options();
        let mode = self.initial_mode_of(&rt.program, rt.main).filter(|m| m.streamable);
        if let Some(mode) = mode {
            if let Some(stream) = rt.open_stream(uri, rt.main, &mode.accumulators, None, options.clone())? {
                return rt
                    .with_stream(&stream, |root| self.execute_with(rt, None, Some(&Sequence::one(Item::Node(root)))));
            }
        }
        let options = options.document_uri(uri.clone()).line_numbers(true);
        let source = crate::loader::read_document_with(&rt.xpath.resources, uri, &options, rt.budget());
        let source = Item::Node(source.map_err(|error| error.in_document(uri))?);
        self.execute_with(rt, mode.is_none().then_some(&source), Some(&Sequence::one(source.clone())))
    }

    /// The mode for the source, unless something else than a mode is executed.
    fn initial_mode_of<'p>(&self, program: &'p Program, main: usize) -> Option<&'p Mode> {
        let package = program.packages.get(main)?;
        let name = match &self.start {
            Start::Default => &package.default_mode,
            Start::Mode(name) => name,
            Start::Template(_) | Start::Function(..) => return None,
        };
        program.modes.get(*package.modes.get(name)?)
    }

    fn execute_with(
        &self,
        rt: &Rc<Runtime>,
        global_item: Option<&Item>,
        selection: Option<&Sequence>,
    ) -> Result<Results> {
        if let Some(item) = global_item {
            let item = self.prepared(rt, item, None)?;
            rt.global_item.replace(item);
        }
        self.check_global_item(rt)?;
        let selection = match selection {
            Some(items) => {
                let mut out = Vec::with_capacity(items.len());
                let mut trees = HashMap::new();
                for item in items.iter() {
                    out.extend(self.prepared(rt, item, (items.len() > 1).then_some(&mut trees))?);
                }
                Some(Sequence::from_vec(out))
            }
            None => None,
        };
        rt.check_parameters()?;
        let format = rt.adapted(rt.format_of(rt.main, None)?, true);
        let is_function = matches!(self.start, Start::Function(..));
        let builds_tree = self.build_tree.unwrap_or((!is_function || self.function_trees) && format.builds_tree());
        let mut out = format.out(builds_tree, self.output_uri.as_deref());
        rt.write_in_parts(&mut out, builds_tree, self.output_uri.as_deref(), &format);
        self.begin(rt, selection, &mut out)?;
        let empty = out.is_empty();
        if !empty && rt.results.borrow().iter().any(|r| r.principal) {
            return Err(Error::new(
                "XTDE1490",
                "xsl:result-document writes the principal result, which has other content",
            ));
        }
        let (value, written) = format.finish(out, builds_tree, self.output_uri.as_deref(), rt.budget())?;
        let mut is_absent = empty;
        let uri = self.output_uri.clone();
        let mut principal = ResultTree { uri, value, format, principal: true, complete: true, written, text: None };
        let mut others: Vec<ResultTree> = rt.results.borrow_mut().drain(..).collect();
        if let Some(index) = others.iter().position(|r| r.principal) {
            principal = others.remove(index);
            is_absent = false;
        }
        is_absent &= !others.is_empty();
        if let Some(destination) = rt.destination.as_ref().filter(|_| !is_absent) {
            principal.write_to(destination, rt)?;
        }
        for result in others.iter_mut().chain([&mut principal]) {
            result.value = rt.export(std::mem::take(&mut result.value))?;
        }
        Ok(Results { principal, others, is_absent })
    }

    /// `xsl:global-context-item` (§3.5.6)
    fn check_global_item(&self, rt: &Rc<Runtime>) -> Result<()> {
        let Some(package) = rt.program.packages.get(rt.main) else { return Ok(()) };
        let item = rt.global_item.borrow().clone();
        let mut others = rt.program.packages.iter().enumerate().filter(|(i, _)| *i != rt.main);
        if others.any(|(_, p)| p.context.usage == Usage::Required) {
            let message = "a used package requires a global context item, which only the top-level package has";
            return Err(Error::new("XTTE0590", message));
        }
        match (package.context.usage, item) {
            (Usage::Required, None) => {
                // The specification has no code; this is that of W3C bug 30173.
                return Err(Error::new("XTDE3086", "the stylesheet needs a global context item"));
            }
            (Usage::Absent, _) => {
                rt.global_item.replace(None);
            }
            (_, Some(item)) => {
                if let Some(ty) = &package.context.ty {
                    if !ty.matches_within(&Sequence::one(item), rt.budget())? {
                        return Err(Error::new("XTTE0590", format!("the global context item is not of the type {ty}")));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn begin(&self, rt: &Rc<Runtime>, selection: Option<Sequence>, out: &mut Out) -> Result<()> {
        let program = Arc::clone(&rt.program);
        let Some(package) = program.packages.get(rt.main) else { return Ok(()) };
        let visible = |visibility: Visibility| !package.explicit || visibility.is_visible();
        let passed = Passed { plain: self.passed.clone(), tunnel: Rc::new(self.tunnel.clone()) };
        let dynamic = Dynamic { output_uri: self.output_uri.as_deref().map(Rc::from), ..Dynamic::default() };
        let mut cx = Cx { focus: None, dynamic: Rc::new(dynamic) };
        let initial = QName::with_prefix(Some("xsl"), Some(XSL), "initial-template");
        let start = match &self.start {
            Start::Default if selection.is_none() => &Start::Template(initial),
            Start::Default => &Start::Mode(package.default_mode.clone()),
            other => other,
        };
        match start {
            Start::Template(name) => {
                let found = package.templates.get(name).filter(|(_, v)| visible(*v));
                let index = found.and_then(|(symbol, _)| program.template_symbols.get(*symbol));
                let index = index.copied().ok_or_else(|| {
                    Error::new("XTDE0040", format!("there is no template '{}' to start with", name.lexical()))
                })?;
                let item = match &selection {
                    Some(items) => items.first().cloned(),
                    None => rt.global_item.borrow().clone(),
                };
                cx.focus = item.map(Focus::on);
                let missing = program
                    .templates
                    .get(index)
                    .into_iter()
                    .flat_map(|t| &t.params)
                    .find(|p| p.required && !p.tunnel && !passed.plain.iter().any(|(n, _)| *n == p.name));
                if let Some(param) = missing {
                    let message = format!("there is no value for the parameter ${}", param.name.lexical());
                    return Err(Error::new("XTDE0700", message));
                }
                rt.call_template(index, passed, &cx, nimloth_xpath::Joining::alone(), out)
            }
            Start::Function(name, arguments) => {
                let found = package.functions.get(&(name.clone(), arguments.len())).filter(|(_, v)| v.is_visible());
                let symbol = found.map(|(symbol, _)| *symbol).ok_or_else(|| {
                    let name = format!("{}#{}", name.lexical(), arguments.len());
                    Error::new("XTDE0041", format!("there is no function {name} to start with"))
                })?;
                // The arguments are converted as in a call from an expression.
                let index = program.function_symbols.get(symbol).copied().unwrap_or(usize::MAX);
                let params = program.functions.get(index).map(|f| f.params.as_slice()).unwrap_or_default();
                let arguments = arguments
                    .iter()
                    .zip(params)
                    .map(|(value, ty)| rt.convert(value.clone(), ty, "XPTY0004"))
                    .collect::<Result<Vec<_>>>()?;
                let value = rt.call_function(symbol, &arguments)?;
                out.sequence(&value, rt.budget())
            }
            Start::Default => Ok(()),
            Start::Mode(name) => {
                let Some(selection) = selection else {
                    return Err(Error::new("XTDE0044", "the transformation has no initial match selection"));
                };
                let eligible = |index: &usize| {
                    let mode = program.modes.get(*index);
                    *name == package.default_mode
                        || mode
                            .is_some_and(|m| if m.declared { m.visibility.is_visible() } else { !m.rules.is_empty() })
                };
                let mode = match package.modes.get(name) {
                    // This mode is always there, with the built-in rules.
                    Some(mode) if name.is_none() => Some(*mode),
                    Some(mode) => Some(*mode).filter(eligible),
                    None => None,
                };
                let mode = mode.ok_or_else(|| {
                    let name = name.as_ref().map(QName::lexical).unwrap_or_else(|| "#unnamed".to_owned());
                    Error::new("XTDE0045", format!("there is no mode '{name}' to start with"))
                })?;
                // §18.2.2: the mode says which accumulators the documents have.
                if let Some(mode) = program.modes.get(mode) {
                    for node in selection.iter().filter_map(Item::as_node).filter(|n| !n.is_streamed()) {
                        rt.restrict_accumulators(node, &mode.accumulators);
                    }
                }
                rt.apply(&selection, mode, &passed, &cx, out)
            }
        }
    }
}

/// What a transformation left behind, whether it succeeded or not.
#[derive(Debug)]
pub struct Outcome {
    result: Result<Results>,
    messages: Vec<Message>,
    warnings: Vec<String>,
    steps: u64,
    streamed: usize,
    profile: Option<Profile>,
}

impl Outcome {
    fn failed(error: Error) -> Self {
        Self { result: Err(error), messages: Vec::new(), warnings: Vec::new(), steps: 0, streamed: 0, profile: None }
    }

    /// How many documents were processed while they were read, without having
    /// all of them in memory. Those of constructs that are declared to be
    /// streamable are, if the analysis of the stylesheet finds that all of these
    /// constructs are guaranteed to be (XSLT 3.0 §19).
    pub fn streamed_documents(&self) -> usize {
        self.streamed
    }

    /// The steps that it took (see [`WorkBudget`]).
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// Where the time went, if [`Transformation::profile`] asked for it. It is also there
    /// if the transformation failed.
    pub fn profile(&self) -> Option<&Profile> {
        self.profile.as_ref()
    }

    /// The messages of `xsl:message` and of failed assertions, in order.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// What is suspicious about the transformation, but not an error.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The results.
    ///
    /// # Errors
    ///
    /// The error that ended the transformation.
    pub fn into_result(self) -> Result<Results> {
        self.result
    }

    /// The results, without giving up the messages.
    ///
    /// # Errors
    ///
    /// The error that ended the transformation.
    pub fn result(&self) -> std::result::Result<&Results, &Error> {
        self.result.as_ref()
    }
}

/// The results of a transformation.
#[derive(Clone, Debug)]
pub struct Results {
    principal: ResultTree,
    others: Vec<ResultTree>,
    is_absent: bool,
}

impl Results {
    /// The principal result.
    pub fn principal(&self) -> &ResultTree {
        &self.principal
    }

    /// Whether there is no principal result: it is empty, and
    /// `xsl:result-document` has written others (§25.1).
    pub fn principal_is_absent(&self) -> bool {
        self.is_absent
    }

    /// The results of `xsl:result-document` with other URIs.
    pub fn secondary(&self) -> &[ResultTree] {
        &self.others
    }
}

/// A message of `xsl:message` or `xsl:assert`.
#[derive(Clone, Debug)]
pub struct Message {
    content: Node,
    code: Option<QName>,
    terminate: bool,
}

impl Message {
    /// The content, a document node.
    pub fn content(&self) -> &Node {
        &self.content
    }

    /// The error code of the message.
    pub fn code(&self) -> Option<&QName> {
        self.code.as_ref()
    }

    /// Whether the message ended the transformation, unless the error was
    /// caught.
    pub fn is_terminating(&self) -> bool {
        self.terminate
    }
}

impl From<MessageRecord> for Message {
    fn from(record: MessageRecord) -> Self {
        Self { content: record.content, code: record.code, terminate: record.terminate }
    }
}
