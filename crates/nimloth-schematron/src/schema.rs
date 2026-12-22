//! Compiling schemas and validating documents.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use nimloth_functions::{EvaluationLimits, Resources, SharedFunctionHost};
use nimloth_xdm::stack::{PROGRAM_STACK, one_after_another};
use nimloth_xdm::uri::file_path_to_uri;
use nimloth_xdm::{CancellationToken, Document, Error, Item, NimlothCode, Node, QName, Result, Sequence, WorkBudget};
use nimloth_xml::ParseOptions;
use nimloth_xslt::{Stylesheet, StylesheetBuilder, Transformation};

use crate::load::{Loader, place};
use crate::model::{Model, Phase, RuleSet};
use crate::report::{Header, PatternInfo, Report};
use crate::sheet::{self, Output};
use crate::{ALL_PHASES, ANY_PHASE, DEFAULT_PHASE};

struct Pattern {
    info: Arc<PatternInfo>,
    sheet: Stylesheet,
    outputs: Vec<Output>,
}

/// The patterns of a phase.
struct Variant {
    header: Arc<Header>,
    patterns: Vec<Pattern>,
}

struct Program {
    /// There is one, unless the phase depends on the document.
    variants: Vec<Variant>,
    /// Yields the number of the variant for a document.
    chooser: Option<Stylesheet>,
    title: Option<String>,
    phase: String,
    phases: Vec<String>,
    warnings: Vec<String>,
}

/// A compiled schema for one phase. It is immutable, cheap to clone, and safe
/// to share between threads.
#[derive(Clone)]
pub struct Schema {
    program: Arc<Program>,
}

impl fmt::Debug for Schema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let patterns: usize = self.program.variants.iter().map(|v| v.patterns.len()).sum();
        f.debug_struct("Schema").field("phase", &self.program.phase).field("patterns", &patterns).finish()
    }
}

impl Schema {
    /// Compiles a schema given as text, without access to other documents.
    ///
    /// # Errors
    ///
    /// Parse errors and those of [`SchemaBuilder::compile`].
    pub fn parse(text: &str) -> Result<Schema> {
        let document = nimloth_xml::parse_str(text, &ParseOptions::default().line_numbers(true))?;
        Self::builder().compile(&document.root())
    }

    /// Compiles a schema from a file. Documents that it includes or imports are
    /// read from the file system as well, but never from the network.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0004` if the file cannot be read, parse errors, and those of
    /// [`SchemaBuilder::compile`].
    pub fn from_file(path: impl AsRef<Path>) -> Result<Schema> {
        let path = path.as_ref();
        let unread = |e| Error::nimloth(NimlothCode::Resource, format!("cannot read {}: {e}", path.display()));
        let bytes = std::fs::read(path).map_err(unread)?;
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.into());
        let uri = file_path_to_uri(&absolute.display().to_string());
        let options = ParseOptions::default().document_uri(uri).line_numbers(true);
        let document = nimloth_xml::parse_document(&bytes, &options)?;
        let mut resources = Resources::new();
        resources.allow_file_access(true);
        Self::builder().resources(Arc::new(resources)).compile(&document.root())
    }

    /// Starts compiling a schema that needs a phase or other documents.
    pub fn builder() -> SchemaBuilder {
        SchemaBuilder::default()
    }

    /// Validates a document with the default settings.
    ///
    /// # Errors
    ///
    /// Those of [`Validation::run`].
    pub fn validate(&self, document: &Node) -> Result<Report> {
        Validation::new(self).run(document)
    }

    /// The title of the schema.
    pub fn title(&self) -> Option<&str> {
        self.program.title.as_deref()
    }

    /// The phase that it was compiled for, `#ALL` for all patterns, and `#ANY` if it depends on the
    /// document. Then [`Report::phase`] names the one that was chosen.
    pub fn phase(&self) -> &str {
        &self.program.phase
    }

    /// The names of the phases that the schema has.
    pub fn phases(&self) -> &[String] {
        &self.program.phases
    }

    /// What is suspicious about the schema, but not an error.
    pub fn warnings(&self) -> &[String] {
        &self.program.warnings
    }
}

/// Compiles a [`Schema`].
#[derive(Clone, Debug, Default)]
pub struct SchemaBuilder {
    resources: Arc<Resources>,
    phase: Option<String>,
    max_steps: Option<u64>,
    cancellation: Option<CancellationToken>,
    /// What the stylesheets of all patterns have in common.
    sheets: StylesheetBuilder,
}

impl SchemaBuilder {
    /// Where included documents and modules of XSLT come from. By default,
    /// none are available.
    #[must_use]
    pub fn resources(mut self, resources: Arc<Resources>) -> Self {
        self.resources = resources;
        self
    }

    /// Chooses a phase: its name, `#ALL` for all patterns, or `#DEFAULT` for
    /// the one that the schema names as its default, which is also what counts
    /// without this call. If the schema names none, it has all patterns.
    ///
    /// With `#ANY`, every document chooses: the first phase counts whose condition holds, its attribute
    /// `when`. The expression is evaluated at the root of the document, and sees the variables of the
    /// schema. If no condition holds, the validation is the error `nmlt:NMLT0005`.
    #[must_use]
    pub fn phase(mut self, name: &str) -> Self {
        self.phase = Some(name.to_owned());
        self
    }

    /// Adds a function that is written in Rust, for the expressions of the schema. It
    /// is as for [`StylesheetBuilder::function`].
    ///
    /// # Errors
    ///
    /// Those of [`StylesheetBuilder::function`].
    pub fn function(
        mut self,
        name: QName,
        parameters: &[&str],
        result: &str,
        function: impl Fn(&[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
    ) -> Result<Self> {
        self.sheets = self.sheets.function(name, parameters, result, function)?;
        Ok(self)
    }

    /// Declares a function that every validation answers itself, with the
    /// [host](nimloth_functions::FunctionHost) given to [`Validation::functions`], for example to
    /// look up what is known about a customer.
    ///
    /// # Errors
    ///
    /// Those of [`StylesheetBuilder::function`].
    pub fn declare_function(mut self, name: QName, parameters: &[&str], result: &str) -> Result<Self> {
        self.sheets = self.sheets.declare_function(name, parameters, result)?;
        Ok(self)
    }

    /// Limits the number of steps for reading the schema and for compiling
    /// each pattern (see [`WorkBudget`]).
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

    /// Compiles a schema. The node is its document or its outermost element.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0006` if the schema is not valid, `nmlt:NMLT0002` if it uses
    /// something that is not supported, `nmlt:NMLT0004` if a document is
    /// missing, `nmlt:NMLT0005` if there is no such phase, and the static errors
    /// of XPath and XSLT.
    pub fn compile(self, schema: &Node) -> Result<Schema> {
        one_after_another(PROGRAM_STACK, || self.compile_here(schema))?
    }

    fn compile_here(self, schema: &Node) -> Result<Schema> {
        let budget = WorkBudget::new(self.max_steps.unwrap_or(u64::MAX)).with_cancellation(self.cancellation.clone());
        let model = Model::read(schema, Loader::new(Arc::clone(&self.resources), budget))?;
        if self.phase.as_deref() == Some(ANY_PHASE) {
            return self.conditional(model);
        }
        let phase = self.chosen_phase(&model)?;
        let variants = vec![self.variant(&model, phase)?];
        let chosen = phase.map_or(ALL_PHASES, |p| &p.id).to_owned();
        Ok(Self::program(model, chosen, variants, None))
    }

    /// All errors that can be found in the schema at once, for editors, without regard to phases. They are like those of
    /// [`StylesheetBuilder::check`](nimloth_xslt::StylesheetBuilder::check). What is wrong with the structure is found
    /// before the expressions, and then it is the only error.
    ///
    /// ```
    /// use nimloth_schematron::Schema;
    ///
    /// let text = "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern>
    ///     <rule context='a['><assert test='$x'/><report test='f()'/></rule></pattern></schema>";
    /// let document = nimloth_xml::parse_document(text.as_bytes(), &nimloth_xml::ParseOptions::default())?;
    /// assert_eq!(Schema::builder().check(&document.root()).len(), 3);
    /// # Ok::<(), nimloth_xdm::Error>(())
    /// ```
    pub fn check(self, schema: &Node) -> Vec<Error> {
        one_after_another(PROGRAM_STACK, || self.check_here(schema)).unwrap_or_else(|error| vec![error])
    }

    fn check_here(self, schema: &Node) -> Vec<Error> {
        let budget = WorkBudget::new(self.max_steps.unwrap_or(u64::MAX)).with_cancellation(self.cancellation.clone());
        let model = match Model::read(schema, Loader::new(Arc::clone(&self.resources), budget)) {
            Ok(model) => model,
            Err(error) => return vec![error],
        };
        let mut sheets: Vec<Result<Document>> =
            model.sets.iter().map(|set| sheet::make(&model, None, set).map(|(document, _)| document)).collect();
        let conditions: Vec<_> = model.phases.iter().filter_map(|phase| phase.when.as_ref()).enumerate().collect();
        if !conditions.is_empty() {
            sheets.push(sheet::choose(&model, conditions.into_iter()));
        }
        let mut all = Vec::new();
        for sheet in sheets {
            match sheet {
                Ok(sheet) => all.extend(self.sheets().check(&sheet.root())),
                Err(error) => all.push(error),
            }
        }
        // What all patterns have in common is checked with each of them.
        let mut known = std::collections::HashSet::new();
        all.retain(|e: &Error| known.insert((e.to_string(), e.origin().and_then(|o| o.expression.clone()))));
        all
    }

    /// Compiles all phases that have a condition.
    fn conditional(&self, model: Model) -> Result<Schema> {
        let conditions = || model.phases.iter().filter_map(|phase| Some((phase, phase.when.as_ref()?)));
        let variants = conditions().map(|(phase, _)| self.variant(&model, Some(phase))).collect::<Result<Vec<_>>>()?;
        if variants.is_empty() {
            return Err(Error::nimloth(
                NimlothCode::InvalidArgument,
                "no phase of the schema has a condition ('when')",
            ));
        }
        let sheet = sheet::choose(&model, conditions().map(|(_, when)| when).enumerate())?;
        let chooser = self.sheet(&model, &sheet)?;
        Ok(Self::program(model, ANY_PHASE.to_owned(), variants, Some(chooser)))
    }

    fn program(model: Model, phase: String, variants: Vec<Variant>, chooser: Option<Stylesheet>) -> Schema {
        let phases = model.phases.iter().map(|p| p.id.clone()).collect();
        let program = Program { variants, chooser, title: model.title, phase, phases, warnings: model.warnings };
        Schema { program: Arc::new(program) }
    }

    fn variant(&self, model: &Model, phase: Option<&Phase>) -> Result<Variant> {
        let is_active = |set: &&RuleSet| match phase {
            Some(phase) => phase.active.iter().any(|(id, _)| set.id.as_ref() == Some(id)),
            None => true,
        };
        let mut patterns = Vec::new();
        for set in model.sets.iter().filter(is_active) {
            patterns.push(self.pattern(model, phase, set)?);
        }
        let header = Header {
            title: model.title.clone(),
            version: model.version.clone(),
            edition: model.edition.clone(),
            phase: phase.map_or(ALL_PHASES, |p| &p.id).to_owned(),
            namespaces: model.namespaces.clone(),
            paragraphs: model.paragraphs.clone(),
        };
        Ok(Variant { header: Arc::new(header), patterns })
    }

    /// `None` stands for all patterns.
    fn chosen_phase<'m>(&self, model: &'m Model) -> Result<Option<&'m Phase>> {
        let find = |name: &str| model.phases.iter().find(|p| p.id == name);
        match self.phase.as_deref().unwrap_or(DEFAULT_PHASE) {
            ALL_PHASES => Ok(None),
            DEFAULT_PHASE => match model.default_phase.as_deref().map(str::trim) {
                None | Some(ALL_PHASES) => Ok(None),
                Some(name) => find(name).map(Some).ok_or_else(|| {
                    crate::load::invalid(&model.node, format!("the default phase '{name}' does not exist"))
                }),
            },
            name => find(name).map(Some).ok_or_else(|| {
                Error::nimloth(NimlothCode::InvalidArgument, format!("the schema has no phase '{name}'"))
            }),
        }
    }

    fn pattern(&self, model: &Model, phase: Option<&Phase>, set: &RuleSet) -> Result<Pattern> {
        let (document, outputs) = sheet::make(model, phase, set)?;
        let info = PatternInfo {
            is_group: set.is_group,
            id: set.id.clone(),
            title: set.title.clone(),
            role: set.role.clone(),
            has_documents: set.documents.is_some(),
        };
        Ok(Pattern { info: Arc::new(info), sheet: self.sheet(model, &document)?, outputs })
    }

    fn sheet(&self, model: &Model, document: &Document) -> Result<Stylesheet> {
        self.sheets().compile(&document.root()).map_err(|e| e.with_origin(&place(&model.node)))
    }

    fn sheets(&self) -> StylesheetBuilder {
        let mut builder = self.sheets.clone().resources(Arc::clone(&self.resources));
        if let Some(steps) = self.max_steps {
            builder = builder.max_steps(steps);
        }
        if let Some(token) = &self.cancellation {
            builder = builder.cancellation(token.clone());
        }
        builder
    }
}

/// A validation with its settings.
#[derive(Clone)]
pub struct Validation<'s> {
    schema: &'s Schema,
    resources: Arc<Resources>,
    limits: EvaluationLimits,
    cancellation: Option<CancellationToken>,
    max_stack_bytes: Option<usize>,
    functions: Option<SharedFunctionHost>,
    profile: bool,
}

impl fmt::Debug for Validation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Validation").field("schema", self.schema).field("limits", &self.limits).finish_non_exhaustive()
    }
}

impl<'s> Validation<'s> {
    /// A validation with the default settings: no resources, and no limit for
    /// the steps.
    pub fn new(schema: &'s Schema) -> Self {
        Self {
            schema,
            resources: Arc::default(),
            limits: EvaluationLimits::default(),
            cancellation: None,
            max_stack_bytes: None,
            functions: None,
            profile: false,
        }
    }

    /// Where the documents come from that rules refer to with `fn:document` and
    /// `fn:doc`, and patterns with `documents`. By default, none are available.
    #[must_use]
    pub fn resources(mut self, resources: Arc<Resources>) -> Self {
        self.resources = resources;
        self
    }

    /// Answers the calls of the functions that [`SchemaBuilder::declare_function`]
    /// declared. Without this, they are the error `err:XPDY0002`.
    #[must_use]
    pub fn functions(mut self, host: SharedFunctionHost) -> Self {
        self.functions = Some(host);
        self
    }

    /// Limits what the validation may use. The steps count for all patterns
    /// together. The limit of the stack does not count here (see
    /// [`Validation::max_stack_bytes`]).
    #[must_use]
    pub fn limits(mut self, limits: EvaluationLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Limits the stack for functions and templates of the schema that call each
    /// other.
    #[must_use]
    pub fn max_stack_bytes(mut self, bytes: usize) -> Self {
        self.max_stack_bytes = Some(bytes);
        self
    }

    /// Cancels the validation from another thread (`nmlt:NMLT0008`).
    #[must_use]
    pub fn cancellation(mut self, token: CancellationToken) -> Self {
        self.cancellation = Some(token);
        self
    }

    /// Measures what rules, assertions and variables take, for [`Report::profile`]. Rules are
    /// templates there, and tests expressions. By default, that does not happen, as it makes the
    /// validation slower.
    #[must_use]
    pub fn profile(mut self, profile: bool) -> Self {
        self.profile = profile;
        self
    }

    /// Validates a document, or an element with its content.
    ///
    /// # Errors
    ///
    /// Only if validity cannot be decided: dynamic errors in expressions, limits,
    /// documents that are missing, and `nmlt:NMLT0005` if the phase depends on the document and no
    /// condition holds.
    pub fn run(&self, document: &Node) -> Result<Report> {
        // There is a program for each pattern, and most of them take less time than a thread for it.
        one_after_another(self.max_stack_bytes.unwrap_or(PROGRAM_STACK), || self.run_here(document))?
    }

    fn run_here(&self, document: &Node) -> Result<Report> {
        let program = &self.schema.program;
        let mut steps = self.limits.max_steps;
        let chosen = match &program.chooser {
            None => Some(0),
            Some(chooser) => {
                let outcome = self.transformation(chooser, document.root(), steps).run();
                steps = steps.saturating_sub(outcome.steps());
                let results = outcome.into_result()?;
                match results.principal().value().first() {
                    Some(Item::Atomic(number)) => number.to_f64().map(|number| number as usize),
                    _ => None,
                }
            }
        };
        let variant = chosen.and_then(|number| program.variants.get(number)).ok_or_else(|| {
            let message = "no phase has a condition ('when') that holds for the document";
            Error::nimloth(NimlothCode::InvalidArgument, message)
        })?;
        let mut report = Report::new(Arc::clone(&variant.header));
        for pattern in &variant.patterns {
            let outcome = self.transformation(&pattern.sheet, document.clone(), steps).profile(self.profile).run();
            steps = steps.saturating_sub(outcome.steps());
            if let Some(profile) = outcome.profile() {
                report.measured(profile.clone());
            }
            let results = outcome.into_result()?;
            report.add(&pattern.info, &pattern.outputs, results.principal().value())?;
        }
        Ok(report)
    }

    fn transformation<'t>(&self, sheet: &'t Stylesheet, source: Node, steps: u64) -> Transformation<'t> {
        let mut run = Transformation::new(sheet)
            .initial_mode(Some(sheet::start_mode()))
            .source(source)
            .build_tree(false)
            .resources(Arc::clone(&self.resources))
            .limits(self.limits.clone().max_steps(steps));
        if let Some(token) = &self.cancellation {
            run = run.cancellation(token.clone());
        }
        if let Some(host) = &self.functions {
            run = run.functions(Arc::clone(host));
        }
        if let Some(bytes) = self.max_stack_bytes {
            run = run.max_stack_bytes(bytes);
        }
        run
    }
}
