//! Documents and programs of one instance, and the requests about them.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use nimloth::schematron;
use nimloth::xquery::{self, Execution, ModuleFunction, Query};
use nimloth::xslt::{ResultTree, Stylesheet, TransformFunction, Transformation};
use nimloth::{
    Document, Error, EvaluationLimits, Expression, Item, NimlothCode, Node, NodeKind, ParseOptions, QName, Resources,
    Result, RootMode, Schema, Sequence, ValidationOptions, XPath, text_as_bytes,
};
use nimloth_xdm::stack::on_this_stack;

use crate::convert::{Exporter, item, sequence};
use crate::functions::{Caller, Declaration, Declared, Scopes, declarations};
use crate::host::Host;
use crate::report::Report;
use crate::request::{Options, date_time, name, number, source_text, whole, wrong, xml_version};
use crate::wire::Value;

/// The stack of a request. The memory of a WebAssembly module has enough for
/// [`MAX_STACK`], see `build.rs`, but JavaScript engines have a second stack
/// that grows with it (ADR 0025).
const DEFAULT_STACK: usize = 576 << 10;
const MIN_STACK: u64 = 64 << 10;
const MAX_STACK: u64 = 14 << 20;

/// What JavaScript knows by a number.
enum Object {
    Resources(Arc<Resources>),
    Schema(Schema),
    Schematron(schematron::Schema, Declared),
    Expression(Expression, Declared),
    Stylesheet(Stylesheet, Declared),
    /// With the variables that it has without declaring them.
    Query(Query, Vec<QName>, Declared),
    /// A result of a stylesheet.
    Tree(ResultTree),
    /// A result of a query.
    Result(xquery::Outcome),
}

/// Answers requests. What they create stays until a request frees it.
pub struct Session {
    objects: HashMap<u32, Object>,
    scopes: Scopes,
    last: u32,
    /// The number of the request that is being answered, for functions.
    current: Arc<AtomicU32>,
    stack: usize,
    host: Host,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// A session without any documents or programs.
    pub fn new() -> Self {
        Self {
            objects: HashMap::new(),
            scopes: Scopes::default(),
            last: 0,
            current: Arc::default(),
            stack: DEFAULT_STACK,
            host: Host::none(),
        }
    }

    /// The same, with a function that is asked for documents in pieces and the results
    /// of functions, and gets the pieces of results. It gets a message in the format of requests, and whether
    /// the answer may take time.
    pub fn with_host(ask: impl Fn(&[u8], bool) -> std::io::Result<Vec<u8>> + Send + Sync + 'static) -> Self {
        Self { host: Host::new(ask), ..Self::new() }
    }

    /// The number of things that have not been freed.
    pub fn len(&self) -> usize {
        self.objects.len() + self.scopes.len()
    }

    /// Whether everything has been freed.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Answers a request, an object with the operation `do`. The response is
    /// an object with the property `ok`, or `error` if the request failed.
    pub fn answer(&mut self, request: &[u8]) -> Vec<u8> {
        on_this_stack(self.stack, || self.respond(request)).encode()
    }

    fn respond(&mut self, request: &[u8]) -> Value {
        let scope = self.next();
        self.current.store(scope, Ordering::Relaxed);
        let mut exporter = Exporter::new(scope);
        let mut report = Report::default();
        let result = Value::decode(request).and_then(|request| self.perform(&request, &mut exporter, &mut report));
        let result = result.and_then(|value| Ok((value, report.export(&mut exporter)?)));
        let mut entries = match result {
            Ok((value, mut entries)) => {
                entries.insert(0, ("ok".to_owned(), value));
                entries
            }
            Err(error) => {
                let mut entries = report.export(&mut exporter).unwrap_or_default();
                entries.insert(0, ("error".to_owned(), exporter.error(&error)));
                entries
            }
        };
        let kept = exporter.finish();
        if !kept.is_empty() {
            self.scopes.insert(scope, kept);
            entries.push(("scope".to_owned(), Value::Number(f64::from(scope))));
        }
        Value::Map(entries)
    }

    /// A number that nothing has.
    fn next(&mut self) -> u32 {
        loop {
            self.last = self.last.wrapping_add(1);
            if self.last != 0 && !self.objects.contains_key(&self.last) && !self.scopes.contains(self.last) {
                return self.last;
            }
        }
    }

    fn store(&mut self, object: Object) -> Value {
        let number = self.next();
        self.objects.insert(number, object);
        Value::Number(f64::from(number))
    }

    fn object(&self, number: &Value) -> Result<&Object> {
        let number = match number {
            Value::Number(number) => whole(*number).and_then(|number| u32::try_from(number).ok()),
            _ => None,
        };
        number.and_then(|number| self.objects.get(&number)).ok_or_else(|| wrong("the object has been freed"))
    }

    /// An item that an earlier response referred to.
    fn find(&self, place: &Value) -> Result<Item> {
        self.scopes.find(place)
    }

    /// What answers the calls of declared functions, if the option `functions` says that
    /// somebody does.
    fn caller(&self, options: &Options<'_>, declared: &Declared) -> Result<Option<Caller>> {
        if !options.flag("functions")?.unwrap_or(false) {
            return Ok(None);
        }
        let mut host = self.host.clone();
        host.waits = options.flag("wait")?.unwrap_or(false);
        Ok(Some(Caller {
            host,
            scopes: self.scopes.clone(),
            declared: Arc::clone(declared),
            current: Arc::clone(&self.current),
            request: self.current.load(Ordering::Relaxed),
        }))
    }

    fn sequence(&self, value: &Value) -> Result<Sequence> {
        sequence(value, &|place| self.find(place))
    }

    fn one_item(&self, value: &Value) -> Result<Item> {
        item(value, &|place| self.find(place))
    }

    /// A node, or a document that is given as text or bytes.
    fn node(&self, value: &Value, key: &str, parsing: &ParseOptions) -> Result<Node> {
        match value {
            Value::Text(text) => Ok(Document::parse_with(text, parsing)?.root()),
            Value::Bytes(bytes) => Ok(Document::parse_bytes(bytes, parsing)?.root()),
            Value::Map(_) => match self.one_item(value)? {
                Item::Node(node) => Ok(node),
                _ => Err(wrong(&format!("'{key}' must be a node or a document"))),
            },
            _ => Err(wrong(&format!("'{key}' must be a node or a document"))),
        }
    }

    /// The same, but not a node within a document.
    fn document(&self, value: &Value, key: &str, parsing: &ParseOptions) -> Result<Document> {
        let node = self.node(value, key, parsing)?;
        match node.kind() {
            NodeKind::Document => Ok(node.document().clone().into()),
            _ => Err(wrong(&format!("'{key}' must be a whole document"))),
        }
    }

    fn perform(&mut self, request: &Value, exporter: &mut Exporter, report: &mut Report) -> Result<Value> {
        let options = Options::new(request)?;
        match options.text("do")?.unwrap_or_default() {
            "start" => self.start(options),
            "free" => self.free(options),
            "parse" => self.parse(options, exporter),
            "node" => self.inspect(options, exporter),
            "serialize" => self.serialize(options, exporter),
            "resources" => self.resources(options),
            "schema" => self.schema(options, report),
            "validate" => self.validate(options, exporter),
            "validate-dtd" => self.validate_dtd(options, exporter),
            "schematron" => self.schematron(options, report),
            "check" => self.check(options, exporter, report),
            "expression" => self.expression(options),
            "evaluate" => self.evaluate(options, exporter, report),
            "stylesheet" => self.stylesheet(options, report),
            "transform" => self.transform(options, report),
            "query" => self.query(options, report),
            "execute" => self.execute(options, report),
            "result" => self.result(options, exporter),
            other => Err(wrong(&format!("there is no operation '{other}'"))),
        }
    }

    fn start(&mut self, options: Options<'_>) -> Result<Value> {
        if let Some(stack) = options.count("stack")? {
            let stack = Some(stack).filter(|stack| (MIN_STACK..=MAX_STACK).contains(stack));
            let stack = stack.and_then(|stack| usize::try_from(stack).ok());
            self.stack = stack.ok_or_else(|| wrong("the option 'stack' must be between 64 KiB and 14 MiB"))?;
        }
        options.finish()?;
        Ok(Value::map([("version", Value::text(nimloth::VERSION)), ("unicode", Value::text(nimloth::UNICODE_VERSION))]))
    }

    fn free(&mut self, options: Options<'_>) -> Result<Value> {
        for number in options.list("numbers")? {
            if let Value::Number(number) = number {
                if let Some(number) = whole(*number).and_then(|number| u32::try_from(number).ok()) {
                    self.objects.remove(&number);
                    self.scopes.remove(number);
                }
            }
        }
        options.finish()?;
        Ok(Value::Null)
    }

    fn parse(&mut self, options: Options<'_>, exporter: &mut Exporter) -> Result<Value> {
        let parsing = self.parsing(&options)?.line_numbers(true);
        let source = options.value("source").ok_or_else(|| wrong("there is no document"))?;
        options.finish()?;
        exporter.node(&self.document(source, "source", &parsing)?.root())
    }

    /// Options for parsing. External entities are only loaded from the
    /// resources of the request.
    fn parsing(&self, options: &Options<'_>) -> Result<ParseOptions> {
        let resources = self.given_resources(options)?;
        Ok(ParseOptions::default()
            .document_uri(options.text("uri")?.map(str::to_owned))
            .base_uri(options.text("baseUri")?.map(str::to_owned))
            .max_steps(options.count("maxSteps")?.unwrap_or(u64::MAX))
            .resolver(resources.parse_options().resolver)
            .skip_unknown_entities(options.flag("skipUnknownEntities")?.unwrap_or(false))
            .skip_element_whitespace(options.flag("skipElementWhitespace")?.unwrap_or(false))
            .xinclude(options.flag("xinclude")?.unwrap_or(false))
            .xinclude_fixup(options.flag("xincludeFixup")?.unwrap_or(true)))
    }

    /// Properties of a node that did not come with it.
    fn inspect(&mut self, options: Options<'_>, exporter: &mut Exporter) -> Result<Value> {
        let node = options.value("node").ok_or_else(|| wrong("there is no node"))?;
        let node = self.node(node, "node", &ParseOptions::default())?;
        let what = options.text("what")?.unwrap_or_default();
        options.finish()?;
        let nodes = |exporter: &mut Exporter, nodes: &mut dyn Iterator<Item = Node>| {
            Ok(Value::List(nodes.map(|node| exporter.node(&node)).collect::<Result<_>>()?))
        };
        let node_or_null = |exporter: &mut Exporter, node: Option<Node>| match node {
            Some(node) => exporter.node(&node),
            None => Ok(Value::Null),
        };
        let text_or_null = |exporter: &mut Exporter, text: Option<String>| match text {
            Some(text) => exporter.text(text),
            None => Ok(Value::Null),
        };
        match what {
            "text" => exporter.text(node.string_value()),
            "xml" => exporter.text(nimloth::serialize_node(&node)),
            "children" => nodes(exporter, &mut node.children()),
            "attributes" => nodes(exporter, &mut node.attributes()),
            "parent" => node_or_null(exporter, node.parent()),
            "root" => node_or_null(exporter, Some(node.root())),
            "baseUri" => text_or_null(exporter, node.base_uri()),
            "documentUri" => text_or_null(exporter, node.document_uri().map(str::to_owned)),
            "line" => Ok(node.line().map_or(Value::Null, |line| Value::Number(f64::from(line)))),
            "skippedEntities" => {
                let document = node.document();
                let names = document.skipped_entities();
                Ok(Value::List(names.map(|n| exporter.text(n.to_owned())).collect::<Result<_>>()?))
            }
            "value" => {
                let values = node.typed_value()?.into_iter().map(Item::Atomic).collect();
                exporter.sequence(&Sequence::from_vec(values))
            }
            other => Err(wrong(&format!("nodes have no property '{other}'"))),
        }
    }

    /// `fn:serialize` with parameters in a map.
    fn serialize(&mut self, options: Options<'_>, exporter: &mut Exporter) -> Result<Value> {
        let value = self.sequence(options.value("value").unwrap_or(&Value::Null))?;
        let parameters = self.sequence(options.value("parameters").unwrap_or(&Value::Null))?;
        let limits = self.limits(&options)?;
        options.finish()?;
        let expression = XPath::builder().variable("value")?.variable("parameters")?;
        let expression = expression.compile("serialize($value, $parameters)")?;
        let run = expression.context().limits(limits).variable("value", value)?.variable("parameters", parameters)?;
        // Nobody else has seen this expression, so that places in it would say
        // nothing.
        let result = run.evaluate().map_err(|e| Error::custom(e.code().clone(), e.message()))?;
        exporter.text(result.first().map_or(Ok(String::new()), Item::string_value)?)
    }

    fn resources(&mut self, options: Options<'_>) -> Result<Value> {
        let resources = self.read_resources(&options)?;
        options.finish()?;
        Ok(self.store(Object::Resources(Arc::new(resources))))
    }

    fn read_resources(&self, options: &Options<'_>) -> Result<Resources> {
        let mut resources = Resources::new();
        let mut files = HashMap::new();
        for (uri, content) in options.map("files")? {
            let bytes = match content {
                Value::Text(text) => {
                    resources.add_string(uri, text);
                    text_as_bytes(text)
                }
                Value::Bytes(bytes) => {
                    resources.add_text(uri, bytes.clone());
                    bytes.clone()
                }
                _ => {
                    let document = self.document(content, "files", &ParseOptions::default())?;
                    resources.add_document(uri, document.as_xdm().clone());
                    continue;
                }
            };
            files.insert(uri.clone(), bytes);
        }
        if options.flag("entities")?.unwrap_or(false) {
            resources.set_entity_resolver(Some(Arc::new(Files(files))));
        }
        if let Some(language) = options.text("defaultLanguage")? {
            resources.set_default_language(language)?;
        }
        resources.set_skip_unknown_entities(options.flag("skipUnknownEntities")?.unwrap_or(false));
        resources.set_skip_element_whitespace(options.flag("skipElementWhitespace")?.unwrap_or(false));
        resources.set_xinclude(options.flag("xinclude")?.unwrap_or(false));
        resources.set_xinclude_fixup(options.flag("xincludeFixup")?.unwrap_or(true));
        for (uri, content) in options.map("collections")? {
            let uri = Some(uri.as_str()).filter(|uri| !uri.is_empty());
            resources.add_collection(uri, self.sequence(content)?.to_vec());
        }
        let environment = options.texts("environment")?.into_iter();
        resources.set_environment_variables(environment.map(|(k, v)| (k.to_owned(), v.to_owned())).collect());
        resources.set_transformer(Some(Arc::new(TransformFunction::new())));
        resources.set_module_loader(Some(Arc::new(ModuleFunction::new())));
        Ok(resources)
    }

    /// The option `resources`: the number of resources, or what they consist
    /// of.
    fn given_resources(&self, options: &Options<'_>) -> Result<Arc<Resources>> {
        match options.value("resources") {
            Some(number @ Value::Number(_)) => match self.object(number)? {
                Object::Resources(resources) => Ok(Arc::clone(resources)),
                _ => Err(wrong("the option 'resources' is something else")),
            },
            given => {
                let given = Options::new(given.unwrap_or(&Value::Null))?;
                let resources = self.read_resources(&given)?;
                given.finish()?;
                Ok(Arc::new(resources))
            }
        }
    }

    fn limits(&self, options: &Options<'_>) -> Result<EvaluationLimits> {
        Ok(EvaluationLimits::default()
            .max_depth(100_000)
            .max_steps(options.count("maxSteps")?.unwrap_or(u64::MAX))
            .max_stack_bytes(self.stack))
    }

    fn schema(&mut self, options: Options<'_>, report: &mut Report) -> Result<Value> {
        let resources = self.given_resources(&options)?;
        let parsing = ParseOptions::default().resolver(resources.parse_options().resolver);
        let mut builder = Schema::builder();
        let uri = options.text("uri")?.map(str::to_owned);
        for document in options.list("documents")? {
            let parsing = parsing.clone().document_uri(uri.clone());
            builder = builder.schema(&self.document(document, "documents", &parsing)?);
        }
        if let Some(steps) = options.count("maxSteps")? {
            builder = builder.max_steps(steps);
        }
        builder = builder.allow_undeclared(options.flag("allowUndeclared")?.unwrap_or(false));
        options.finish()?;
        let builder = builder.resolver(move |uri| {
            if let Some(node) = resources.document(uri) {
                return Some(Ok(node.document().clone().into()));
            }
            let bytes = resources.bytes(uri)?.ok()?;
            let options = parsing.clone().document_uri(uri.to_owned());
            Some(Document::parse_bytes(&bytes, &options))
        });
        let schema = builder.build()?;
        report.warnings = schema.warnings().iter().map(|e| e.message().to_owned()).collect();
        Ok(self.store(Object::Schema(schema)))
    }

    fn known_schema(&self, options: &Options<'_>) -> Result<Option<&Schema>> {
        match options.value("schema").map(|number| self.object(number)).transpose()? {
            None => Ok(None),
            Some(Object::Schema(schema)) => Ok(Some(schema)),
            Some(_) => Err(wrong("the option 'schema' is something else")),
        }
    }

    fn validate(&mut self, options: Options<'_>, exporter: &mut Exporter) -> Result<Value> {
        let schema = self.known_schema(&options)?.ok_or_else(|| wrong("there is no schema"))?;
        let document = options.value("document").unwrap_or(&Value::Null);
        let pieces = options.value("pieces").cloned();
        let defaults = ValidationOptions::default();
        let settings = defaults
            .clone()
            .root(if options.flag("lax")?.unwrap_or(false) { RootMode::Lax } else { RootMode::Strict })
            .root_type(options.text("rootType")?.map(|text| name(text, &[])).transpose()?)
            .check_ids(options.flag("checkIds")?.unwrap_or(defaults.check_ids))
            .xml_ids(options.flag("xmlIds")?.unwrap_or(defaults.xml_ids))
            .max_violations(max_violations(&options)?.unwrap_or(defaults.max_violations))
            .max_steps(options.count("maxSteps")?.unwrap_or(defaults.max_steps));
        let mut host = self.host.clone();
        host.waits = options.flag("wait")?.unwrap_or(false);
        options.finish()?;
        let (violations, document) = if let Some(source) = pieces {
            let input: Box<dyn Read + Send> = match source {
                Value::Text(text) => Box::new(std::io::Cursor::new(text_as_bytes(&text))),
                Value::Bytes(bytes) => Box::new(std::io::Cursor::new(bytes)),
                source => Box::new(Later { host, source, input: None }),
            };
            (schema.assess_reader(input, &ParseOptions::default(), &settings)?, None)
        } else {
            let document = self.document(document, "document", &ParseOptions::default().line_numbers(true))?;
            let validation = schema.assess(&document, &settings)?;
            (validation.violations().to_vec(), validation.into_document().ok())
        };
        let valid = Value::Bool(violations.is_empty());
        let violations = violations.iter().map(|violation| {
            Ok(Value::map([
                ("rule", Value::text(violation.rule)),
                ("message", exporter.text(violation.message.clone())?),
                ("path", exporter.text(violation.path.clone())?),
                ("line", violation.line.map_or(Value::Null, |line| Value::Number(f64::from(line)))),
            ]))
        });
        let violations = Value::List(violations.collect::<Result<_>>()?);
        let document = document.map(|document| exporter.node(&document.root())).transpose()?.unwrap_or(Value::Null);
        Ok(Value::map([("valid", valid), ("violations", violations), ("document", document)]))
    }

    fn schematron(&mut self, options: Options<'_>, report: &mut Report) -> Result<Value> {
        let resources = self.given_resources(&options)?;
        let parsing = ParseOptions::default()
            .line_numbers(true)
            .resolver(resources.parse_options().resolver)
            .document_uri(options.text("uri")?.map(str::to_owned));
        let mut builder = schematron::Schema::builder().resources(resources);
        let (functions, declared) = declarations(&options, &options.texts("namespaces")?)?;
        for Declaration { name, parameters, result } in functions {
            builder = builder.declare_function(name, &parameters, result)?;
        }
        if let Some(phase) = options.text("phase")? {
            builder = builder.phase(phase);
        }
        if let Some(steps) = options.count("maxSteps")? {
            builder = builder.max_steps(steps);
        }
        let source = options.value("source").ok_or_else(|| wrong("there is no schema"))?;
        let source = self.node(source, "source", &parsing)?;
        options.finish()?;
        let schema = builder.compile(&source)?;
        report.warnings = schema.warnings().to_vec();
        let title = schema.title().map_or(Value::Null, Value::text);
        let phase = Value::text(schema.phase());
        let phases = Value::List(schema.phases().iter().map(Value::text).collect());
        let number = self.store(Object::Schematron(schema, declared));
        Ok(Value::map([("number", number), ("title", title), ("phase", phase), ("phases", phases)]))
    }

    /// Validates a document with a schema of Schematron.
    fn check(&mut self, options: Options<'_>, exporter: &mut Exporter, said: &mut Report) -> Result<Value> {
        let program = options.value("program").unwrap_or(&Value::Null);
        let Object::Schematron(schema, declared) = self.object(program)? else {
            return Err(wrong("this is no schema"));
        };
        let resources = self.given_resources(&options)?;
        let document = options.value("document").unwrap_or(&Value::Null);
        let document = self.node(document, "document", &resources.source_options().line_numbers(true))?;
        let mut validation = schematron::Validation::new(schema)
            .limits(self.limits(&options)?)
            .max_stack_bytes(self.stack)
            .profile(options.flag("profile")?.unwrap_or(false))
            .resources(resources);
        if let Some(caller) = self.caller(&options, declared)? {
            validation = validation.functions(Arc::new(caller));
        }
        let with_svrl = options.flag("svrl")?.unwrap_or(false);
        options.finish()?;
        let report = validation.run(&document)?;
        said.profile = report.profile().cloned();
        said.warnings = report.warnings().to_vec();
        let findings = report.findings().iter().map(|finding| finding_value(finding, exporter));
        let findings = Value::List(findings.collect::<Result<_>>()?);
        let svrl = if with_svrl { exporter.node(&report.to_svrl()?.root())? } else { Value::Null };
        let fired = number(report.fired_rules());
        let valid = Value::Bool(report.is_valid());
        Ok(Value::map([
            ("valid", valid),
            ("findings", findings),
            ("firedRules", fired),
            ("svrl", svrl),
            ("phase", Value::text(report.phase())),
        ]))
    }

    fn validate_dtd(&mut self, options: Options<'_>, exporter: &mut Exporter) -> Result<Value> {
        let parsing = self.parsing(&options)?;
        let max_violations = max_violations(&options)?.unwrap_or(100);
        let bytes = match options.value("source") {
            Some(Value::Text(text)) => text_as_bytes(text),
            Some(Value::Bytes(bytes)) => bytes.clone(),
            _ => return Err(wrong("'source' must be the text or the bytes of a document")),
        };
        options.finish()?;
        let validation = Document::validate_dtd(&bytes, &parsing, max_violations)?;
        let violations = validation.violations().iter().map(|violation| {
            Ok(Value::map([
                ("rule", Value::text(violation.constraint)),
                ("message", exporter.text(violation.message.clone())?),
                ("line", violation.location.map_or(Value::Null, |l| number(l.line))),
                ("column", violation.location.map_or(Value::Null, |l| number(l.column))),
            ]))
        });
        let violations = Value::List(violations.collect::<Result<_>>()?);
        let document = exporter.node(&validation.document().root())?;
        let valid = Value::Bool(validation.is_valid());
        Ok(Value::map([("valid", valid), ("violations", violations), ("document", document)]))
    }

    fn expression(&mut self, options: Options<'_>) -> Result<Value> {
        let text = options.text("text")?.ok_or_else(|| wrong("there is no expression"))?;
        let mut builder = XPath::builder().stack_budget(self.stack).xml_version(xml_version(&options)?);
        for (prefix, uri) in options.texts("namespaces")? {
            builder = match prefix {
                "" => builder.default_element_namespace(uri),
                _ => builder.namespace(prefix, uri)?,
            };
        }
        for variable in options.names("variables")? {
            builder = builder.variable(variable)?;
        }
        let (functions, declared) = declarations(&options, &options.texts("namespaces")?)?;
        if let Some(uri) = options.text("baseUri")? {
            builder = builder.base_uri(uri);
        }
        if let Some(collation) = options.text("collation")? {
            builder = builder.default_collation(collation)?;
        }
        if let Some(schema) = self.known_schema(&options)? {
            builder = builder.schema(schema);
        }
        if let Some(steps) = options.count("maxSteps")? {
            builder = builder.max_steps(steps);
        }
        options.finish()?;
        // Their types can come from the schema.
        for Declaration { name, parameters, result } in functions {
            builder = builder.declare_function(&name.eqname(), &parameters, result)?;
        }
        let expression = builder.compile(text)?;
        Ok(self.store(Object::Expression(expression, declared)))
    }

    fn evaluate(&mut self, options: Options<'_>, exporter: &mut Exporter, report: &mut Report) -> Result<Value> {
        let program = options.value("program").unwrap_or(&Value::Null);
        let Object::Expression(expression, declared) = self.object(program)? else {
            return Err(wrong("this is no expression"));
        };
        let caller = self.caller(&options, declared)?;
        let mut run = expression.context().limits(self.limits(&options)?).resources(self.given_resources(&options)?);
        if let Some(context) = options.value("context") {
            run = run.item(self.one_item(context)?);
        }
        for (name, value) in options.map("variables")? {
            run = run.variable(name, self.sequence(value)?)?;
        }
        if let Some(minutes) = options.minutes("timezone")? {
            run = run.implicit_timezone(minutes)?;
        }
        if let Some(now) = date_time(&options)? {
            run = run.current_date_time(now);
        }
        if options.flag("trace")?.unwrap_or(false) {
            run = run.trace(report.handler());
        }
        if let Some(caller) = &caller {
            run = run.functions(caller);
        }
        options.finish()?;
        let result = run.evaluate()?;
        exporter.sequence(&result)
    }

    fn stylesheet(&mut self, options: Options<'_>, report: &mut Report) -> Result<Value> {
        let resources = self.given_resources(&options)?;
        let others = ParseOptions::default().line_numbers(true).resolver(resources.parse_options().resolver);
        let uri = options.text("uri")?;
        let parsing = others.clone().document_uri(uri.map(str::to_owned));
        let mut builder = Stylesheet::builder().resources(resources).xml_version(xml_version(&options)?);
        if let Some(uri) = uri {
            builder = builder.base_uri(uri);
        }
        builder = builder
            .allow_unescaped_output(options.flag("unescapedOutput")?.unwrap_or(false))
            .check_streamability(options.flag("checkStreamability")?.unwrap_or(false))
            .prefer_lowest_package_versions(options.flag("lowestPackageVersions")?.unwrap_or(false));
        let (functions, declared) = declarations(&options, &options.texts("namespaces")?)?;
        for Declaration { name, parameters, result } in functions {
            builder = builder.declare_function(name, &parameters, result)?;
        }
        for package in options.list("packages")? {
            builder = builder.package(self.node(package, "packages", &others)?);
        }
        for schema in options.list("schemas")? {
            builder = builder.schema(&self.node(schema, "schemas", &others)?);
        }
        for (name, value) in self.named(&options, "staticParameters")? {
            builder = builder.parameter(name, value);
        }
        if let Some(steps) = options.count("maxSteps")? {
            builder = builder.max_steps(steps);
        }
        let source = options.value("source").ok_or_else(|| wrong("there is no stylesheet"))?;
        let source = self.node(source, "source", &parsing)?;
        options.finish()?;
        let stylesheet = builder.compile(&source)?;
        report.warnings = stylesheet.warnings().to_vec();
        Ok(self.store(Object::Stylesheet(stylesheet, declared)))
    }

    /// Values with a name. The option `namespaces` has the prefixes.
    fn named(&self, options: &Options<'_>, key: &str) -> Result<Vec<(QName, Sequence)>> {
        let namespaces = options.texts("namespaces")?;
        let values = options.map(key)?.iter();
        values.map(|(text, value)| Ok((name(text, &namespaces)?, self.sequence(value)?))).collect()
    }

    fn transform(&mut self, options: Options<'_>, report: &mut Report) -> Result<Value> {
        let program = options.value("program").unwrap_or(&Value::Null);
        let Object::Stylesheet(stylesheet, declared) = self.object(program)? else {
            return Err(wrong("this is no stylesheet"));
        };
        let mut run = Transformation::new(stylesheet).limits(self.limits(&options)?).max_stack_bytes(self.stack);
        if let Some(caller) = self.caller(&options, declared)? {
            run = run.functions(Arc::new(caller));
        }
        let written = options.flag("write")?.unwrap_or(false);
        let mut resources = self.given_resources(&options)?;
        if written {
            let mut host = self.host.clone();
            host.waits = options.flag("wait")?.unwrap_or(false);
            resources = Arc::new(add_streams(&resources, &options, &host)?);
            run = run.write_results(move |uri| host.create(uri));
        }
        let parsing = resources.source_options();
        run = run.resources(resources);
        run = self.start_of_transformation(run, &options, &parsing)?;
        for (name, value) in self.named(&options, "parameters")? {
            run = run.parameter(name, value);
        }
        for (key, tunnel) in [("templateParameters", false), ("tunnelParameters", true)] {
            for (name, value) in self.named(&options, key)? {
                run = run.template_parameter(name, value, tunnel);
            }
        }
        if let Some(uri) = options.text("outputUri")? {
            run = run.output_uri(uri);
        }
        if let Some(version) = options.text("htmlVersion")? {
            run = run.default_html_version(version);
        }
        if let Some(build) = options.flag("buildTree")? {
            run = run.build_tree(build);
        }
        if let Some(profile) = options.flag("profile")? {
            run = run.profile(profile);
        }
        if let Some(assertions) = options.flag("assertions")? {
            run = run.assertions(assertions);
        }
        if let Some(allow) = options.flag("allowEvaluate")? {
            run = run.allow_evaluate(allow);
        }
        if let Some(minutes) = options.minutes("timezone")? {
            run = run.implicit_timezone(minutes)?;
        }
        if let Some(now) = date_time(&options)? {
            run = run.current_date_time(now);
        }
        if options.flag("trace")?.unwrap_or(false) {
            run = run.trace(report.handler());
        }
        options.finish()?;
        let outcome = run.run();
        report.take(&outcome);
        let streamed = outcome.streamed_documents();
        let results = outcome.into_result()?;
        if written {
            return Ok(number(streamed));
        }
        let mut tree = |tree: &ResultTree| {
            let uri = tree.uri().map_or(Value::Null, Value::text);
            Value::map([("number", self.store(Object::Tree(tree.clone()))), ("uri", uri)])
        };
        let principal = if results.principal_is_absent() { Value::Null } else { tree(results.principal()) };
        let secondary = results.secondary().iter().map(tree).collect();
        Ok(Value::map([("principal", principal), ("secondary", Value::List(secondary))]))
    }

    /// The source, and where the stylesheet begins.
    fn start_of_transformation<'s>(
        &self,
        mut run: Transformation<'s>,
        options: &Options<'_>,
        parsing: &ParseOptions,
    ) -> Result<Transformation<'s>> {
        if let Some(source) = options.value("source") {
            run = run.source(self.node(source, "source", parsing)?);
        }
        if let Some(uri) = options.text("sourceUri")? {
            run = run.source_uri(uri);
        }
        if let Some(selection) = options.value("selection") {
            run = run.selection(self.sequence(selection)?);
        }
        if let Some(context) = options.value("globalContext") {
            run = run.global_context_item(Some(self.one_item(context)?));
        }
        let namespaces = options.texts("namespaces")?;
        if let Some(mode) = options.text("initialMode")? {
            run = run.initial_mode(Some(name(mode, &namespaces)?));
        }
        if let Some(template) = options.text("initialTemplate")? {
            run = run.initial_template(name(template, &namespaces)?);
        }
        if let Some(function) = options.text("initialFunction")? {
            let arguments = options.list("arguments")?.iter().map(|value| self.sequence(value));
            run = run.initial_function(name(function, &namespaces)?, arguments.collect::<Result<_>>()?);
        }
        Ok(run)
    }

    fn query(&mut self, options: Options<'_>, report: &mut Report) -> Result<Value> {
        let resources = self.given_resources(&options)?;
        let parsing = ParseOptions::default().resolver(resources.parse_options().resolver);
        let version = xml_version(&options)?;
        let mut builder = Query::builder().resources(resources).xml_version(version);
        let namespaces = options.texts("namespaces")?;
        for (prefix, uri) in &namespaces {
            builder = match *prefix {
                "" => builder.default_element_namespace(uri),
                _ => builder.namespace(prefix, uri)?,
            };
        }
        let mut variables = Vec::new();
        for variable in options.names("variables")? {
            let variable = name(variable, &namespaces)?;
            builder = builder.variable(variable.clone());
            variables.push(variable);
        }
        if let Some(uri) = options.text("baseUri")? {
            builder = builder.base_uri(uri);
        }
        if let Some(collation) = options.text("collation")? {
            builder = builder.default_collation(collation)?;
        }
        for module in options.list("modules")? {
            let module = Options::new(module)?;
            let text = source_text(&module, "text", version)?.ok_or_else(|| wrong("a module has no text"))?;
            let namespace = module.text("namespace")?.ok_or_else(|| wrong("a module has no namespace"))?;
            builder = builder.module(namespace, module.text("uri")?, &text);
            module.finish()?;
        }
        for schema in options.list("schemas")? {
            builder = builder.schema(&self.node(schema, "schemas", &parsing)?);
        }
        if let Some(schema) = self.known_schema(&options)? {
            builder = builder.scope(schema.as_xsd());
        }
        // Their types can come from the schema.
        let (functions, declared) = declarations(&options, &namespaces)?;
        for Declaration { name, parameters, result } in functions {
            builder = builder.declare_function(name, &parameters, result)?;
        }
        if let Some(steps) = options.count("maxSteps")? {
            builder = builder.max_steps(steps);
        }
        let text = source_text(&options, "text", version)?.ok_or_else(|| wrong("there is no query"))?;
        options.finish()?;
        let query = builder.compile(&text)?;
        report.warnings = query.warnings().to_vec();
        Ok(self.store(Object::Query(query, variables, declared)))
    }

    fn execute(&mut self, options: Options<'_>, report: &mut Report) -> Result<Value> {
        let program = options.value("program").unwrap_or(&Value::Null);
        let Object::Query(query, variables, declared) = self.object(program)? else {
            return Err(wrong("this is no query"));
        };
        let mut run = Execution::new(query)
            .limits(self.limits(&options)?)
            .max_stack_bytes(self.stack)
            .resources(self.given_resources(&options)?);
        if let Some(context) = options.value("context") {
            run = run.context_item(Some(self.one_item(context)?));
        }
        for (name, value) in self.named(&options, "variables")? {
            if !variables.contains(&name) && !query.external_variables().any(|(known, _)| *known == name) {
                return Err(wrong(&format!("the query has no external variable ${}", name.lexical())));
            }
            run = run.variable(name, value);
        }
        if let Some(minutes) = options.minutes("timezone")? {
            run = run.implicit_timezone(minutes)?;
        }
        if let Some(now) = date_time(&options)? {
            run = run.current_date_time(now);
        }
        if options.flag("trace")?.unwrap_or(false) {
            run = run.trace(report.handler());
        }
        if let Some(caller) = self.caller(&options, declared)? {
            run = run.functions(Arc::new(caller));
        }
        options.finish()?;
        let outcome = run.run()?;
        report.steps = Some(outcome.steps());
        Ok(self.store(Object::Result(outcome)))
    }

    /// The value of a result, or its text or bytes as the stylesheet or the
    /// query wants them.
    fn result(&mut self, options: Options<'_>, exporter: &mut Exporter) -> Result<Value> {
        let what = options.text("what")?.unwrap_or_default();
        let object = self.object(options.value("number").unwrap_or(&Value::Null))?;
        options.finish()?;
        match (what, object) {
            ("value", Object::Tree(tree)) => exporter.sequence(tree.value()),
            ("value", Object::Result(result)) => exporter.sequence(result.value()),
            ("text", Object::Tree(tree)) => exporter.text(tree.serialize()?),
            ("text", Object::Result(result)) => exporter.text(result.serialize()?),
            ("bytes", Object::Tree(tree)) => tree.to_bytes().map(Value::Bytes),
            ("bytes", Object::Result(result)) => result.to_bytes().map(Value::Bytes),
            _ => Err(wrong("this is no result")),
        }
    }
}

/// The resources with those of the option `streams`: text, bytes, or the number
/// of a source that JavaScript has. Such a number comes in a list with whether
/// the source can be read more than once.
fn add_streams(resources: &Resources, options: &Options<'_>, host: &Host) -> Result<Resources> {
    let mut resources = resources.clone();
    for (uri, source) in options.map("streams")? {
        // They count more than files with the same URI.
        resources.remove(uri);
        let (source, often) = match source {
            Value::Text(text) => {
                resources.add_string(uri, text);
                continue;
            }
            Value::Bytes(bytes) => {
                resources.add_text(uri, bytes.clone());
                continue;
            }
            Value::List(parts) => match parts.as_slice() {
                [source @ Value::Number(_), Value::Bool(often)] => (source.clone(), *often),
                _ => return Err(wrong("a source has no number")),
            },
            _ => return Err(wrong("a source has no number")),
        };
        let host = host.clone();
        if often {
            resources.add_reader(uri, move || host.open(&source));
        } else {
            resources.add_reader_once(uri, Later { host, source, input: None });
        }
    }
    Ok(resources)
}

/// A source that is opened when somebody reads it.
struct Later {
    host: Host,
    source: Value,
    input: Option<Box<dyn Read + Send>>,
}

impl Read for Later {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let input = match self.input.take() {
            Some(input) => input,
            None => self.host.open(&self.source)?,
        };
        self.input.insert(input).read(out)
    }
}

/// External entities from the files of the request.
struct Files(HashMap<String, Vec<u8>>);

impl nimloth::ResourceResolver for Files {
    fn load(&self, uri: &str, _: Option<&str>) -> Result<Option<Vec<u8>>> {
        match self.0.get(uri) {
            Some(bytes) => Ok(Some(bytes.clone())),
            None => {
                let message = format!("there is no file '{uri}' for an external entity");
                Err(Error::nimloth(NimlothCode::Resource, message))
            }
        }
    }
}

fn max_violations(options: &Options<'_>) -> Result<Option<usize>> {
    Ok(options.count("maxViolations")?.map(|n| usize::try_from(n).unwrap_or(usize::MAX)))
}

fn finding_value(finding: &schematron::Finding, exporter: &mut Exporter) -> Result<Value> {
    let text = |text: Option<&str>| text.map_or(Value::Null, Value::text);
    let texts = |texts: &[String]| Value::List(texts.iter().map(Value::text).collect());
    let notes = |notes: &[schematron::Note], exporter: &mut Exporter| -> Result<Value> {
        let note = |note: &schematron::Note| {
            let language = note.language().map_or(Value::Null, Value::text);
            let text = exporter.text(note.text())?;
            Ok(Value::map([("id", Value::text(note.id())), ("language", language), ("text", text)]))
        };
        Ok(Value::List(notes.iter().map(note).collect::<Result<_>>()?))
    };
    let kind = match finding.kind() {
        schematron::FindingKind::FailedAssert => "assert",
        schematron::FindingKind::SuccessfulReport => "report",
    };
    let rule = finding.rule();
    let rule = Value::map([
        ("id", text(rule.id())),
        ("context", Value::text(rule.context())),
        ("role", text(rule.role())),
        ("flags", texts(rule.flags())),
    ]);
    Ok(Value::map([
        ("kind", Value::text(kind)),
        ("id", text(finding.id())),
        ("message", exporter.text(finding.message())?),
        ("location", exporter.text(finding.location())?),
        ("line", finding.line().map_or(Value::Null, |line| Value::Number(f64::from(line)))),
        ("test", Value::text(finding.test())),
        ("role", text(finding.role())),
        ("flags", texts(finding.flags())),
        ("severity", text(finding.severity())),
        ("pattern", text(finding.pattern_id())),
        ("rule", rule),
        ("diagnostics", notes(finding.diagnostics(), exporter)?),
        ("properties", notes(finding.properties(), exporter)?),
        ("node", exporter.node(finding.node())?),
    ]))
}
