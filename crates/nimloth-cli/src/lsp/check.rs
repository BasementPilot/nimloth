//! What is wrong in a document, and where.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use nimloth::{
    Document, Error, ErrorCategory, EvaluationLimits, FileResolver, ParseOptions, ResourceResolver, Resources, Result,
    Schema, SchemaBuilder, Span, ValidationOptions, Validator, schematron, xquery, xslt,
};

use super::json::Json;
use super::project::{Entities, Language, Project, Source, XSD, normalized, resolved, schemas_of};
use super::scan::{Attribute, split, unescape};
use super::text::word_length;
use super::{names, query};

/// How many steps a check takes at most.
const MAX_STEPS: u64 = 200_000_000;

/// Something to be shown in a document.
pub(crate) struct Problem {
    /// The normalized URI of the document.
    pub uri: String,
    pub range: Range<usize>,
    pub is_warning: bool,
    pub code: Option<String>,
    pub message: String,
}

impl Problem {
    fn of(error: &Error, uri: String, range: Range<usize>) -> Problem {
        Problem {
            uri,
            range,
            is_warning: false,
            code: Some(error.code().local_name().to_owned()),
            message: message(error),
        }
    }

    /// Something about the document as a whole.
    fn warning(source: &Source, message: String) -> Problem {
        Problem { uri: source.uri.clone(), range: top(source), is_warning: true, code: None, message }
    }

    pub fn to_json(&self, source: &Source) -> Json {
        let mut entries = vec![
            ("range".to_owned(), source.text.range(&self.range)),
            ("severity".to_owned(), Json::from(if self.is_warning { 2_usize } else { 1 })),
            ("source".to_owned(), "nimloth".into()),
            ("message".to_owned(), self.message.as_str().into()),
        ];
        entries.extend(self.code.as_deref().map(|code| ("code".to_owned(), code.into())));
        Json::Map(entries)
    }
}

#[derive(Clone)]
enum Compiled {
    Structure(Schema),
    Rules(schematron::Schema),
    /// Why there is none.
    Wrong(String),
}

#[derive(Default)]
pub(crate) struct Checker {
    /// Schemas for documents, by what they are made of and whether they are rules.
    schemas: HashMap<(bool, Vec<String>), Compiled>,
    /// The URIs of all their parts, also of those that are not there.
    parts: HashSet<String>,
}

/// Files in the folder of a document, and what editors have of them.
struct Near {
    files: FileResolver,
    folder: String,
    entities: Entities,
}

impl ResourceResolver for Near {
    fn load(&self, uri: &str, public_id: Option<&str>) -> Result<Option<Vec<u8>>> {
        let open = self.entities.bytes(uri).filter(|_| normalized(uri).starts_with(&self.folder));
        if open.is_some() { Ok(open) } else { self.files.load(uri, public_id) }
    }
}

/// How documents are parsed, with the files in the same folder for entities.
fn options(source: &Source) -> ParseOptions {
    let path = nimloth::uri::file_uri_to_path(&source.uri);
    let resolver = path.and_then(|path| {
        let files = FileResolver::new(Path::new(&path).parent()?).ok()?;
        let folder = source.uri.get(..=source.uri.rfind('/')?)?.to_owned();
        Some(Near { files, folder, entities: source.entities.clone() })
    });
    ParseOptions::default()
        .document_uri(source.uri.clone())
        .line_numbers(true)
        .skip_unknown_entities(true)
        .max_steps(MAX_STEPS)
        .resolver(resolver.map(|resolver| Arc::new(resolver) as Arc<dyn ResourceResolver>))
}

fn parse(source: &Source) -> Result<Document> {
    let parsed = || Document::parse_with(source.text.as_str(), &options(source));
    source.parsed.borrow_mut().get_or_insert_with(parsed).clone()
}

/// Where everything comes from: from editors, then from files, and never from the network.
fn resources(project: &Project) -> Arc<Resources> {
    let mut resources = Resources::new();
    resources.allow_file_access(true);
    resources.set_skip_unknown_entities(true);
    resources.set_spelling(normalized);
    for source in project.open_documents() {
        if matches!(source.language, Language::XQuery | Language::Entity) {
            resources.add_string(&source.uri, source.text.as_str());
        } else if let Ok(document) = parse(&source) {
            resources.add_document(&source.uri, document.as_xdm().clone());
        } else {
            // Not the file, which is another text: who needs it finds the same mistake.
            resources.add_text(&source.uri, source.text.as_str().as_bytes().to_vec());
        }
    }
    Arc::new(resources)
}

impl Checker {
    /// Forgets the schemas, after one of them could have changed.
    pub fn forget(&mut self) {
        self.schemas.clear();
        self.parts.clear();
    }

    /// Whether one of the schemas is made of this document as well, or was when it was compiled.
    pub fn has_part(&self, uri: &str) -> bool {
        self.parts.contains(uri)
    }

    /// The problems of a document that is not a part of another, with those in its parts.
    pub fn check(&mut self, project: &mut Project, main: &Rc<Source>) -> Vec<Problem> {
        match main.language {
            Language::XQuery => return check_query(project, main),
            Language::Entity => return Vec::new(),
            _ => {}
        }
        let mut problems = Vec::new();
        for part in project.closure(&main.uri).iter().filter(|p| p.is_open || p.uri == main.uri) {
            if let Err(error) = parse(part) {
                problems.push(Problem::of(&error, part.uri.clone(), place_in(&error, part)));
            }
        }
        // The rest could only be wrong about a document that is not complete.
        let document = match parse(main) {
            Ok(document) if problems.is_empty() => document,
            _ => return problems,
        };
        let root = document.root();
        // A part of a schema that nothing known includes says nothing about the rest.
        let outer = main.scan.root().map_or("", |root| split(main.scan.name(root)).1);
        if main.language == Language::Schematron && outer != "schema" {
            return problems;
        }
        let errors = match main.language {
            Language::Xslt => {
                let mut builder = xslt::Stylesheet::builder().resources(resources(project)).max_steps(MAX_STEPS);
                for package in project.packages(&main.uri) {
                    if let Ok(package) = parse(&package) {
                        builder = builder.package(package.root());
                    }
                }
                builder.check(&root)
            }
            Language::Schematron => {
                schematron::Schema::builder().resources(resources(project)).max_steps(MAX_STEPS).check(&root)
            }
            Language::Xsd => {
                let built = schema_builder(project).schema(&document).allow_undeclared(true).build();
                built.map_or_else(|e| vec![e], |schema| schema.warnings().to_vec())
            }
            _ => return self.validate(project, main, &document),
        };
        for error in &errors {
            let module = error.origin().and_then(|o| o.module.as_deref());
            let uri = module.map_or_else(|| main.uri.clone(), normalized);
            let mut problem = match project.source(&uri) {
                Some(source) => Problem::of(error, uri, range_of(error, &source)),
                None => {
                    let mut problem = Problem::of(error, main.uri.clone(), main.text.whole_line(1));
                    problem.message = format!("in {uri}: {}", problem.message);
                    problem
                }
            };
            // They only count if something is evaluated.
            problem.is_warning = matches!(error.category(), ErrorCategory::Type | ErrorCategory::Dynamic);
            problems.push(problem);
        }
        if main.language == Language::Xsd && errors.iter().any(|e| e.message().starts_with("src-resolve: ")) {
            undefined(&project.closure(&main.uri), &mut problems);
        }
        problems
    }

    /// Validates a document against the schemas that it names.
    fn validate(&mut self, project: &mut Project, source: &Source, document: &Document) -> Vec<Problem> {
        let mut structure = Vec::new();
        let mut rules = Vec::new();
        for (is_rules, href) in schemas_of(&source.scan) {
            if let Some(uri) = resolved(&source.uri, &href) {
                if is_rules { rules.push(vec![uri]) } else { structure.push(uri) }
            }
        }
        let options = ValidationOptions::default().max_steps(MAX_STEPS);
        let limits = EvaluationLimits::default().max_steps(MAX_STEPS);
        let mut validator = Validator::new().resources(resources(project)).options(options).limits(limits);
        for hint in ["warning", "info", "information", "hint"] {
            validator = validator.hint(hint);
        }
        let mut problems = Vec::new();
        let structure = (!structure.is_empty()).then_some((false, structure));
        for (is_rules, uris) in structure.into_iter().chain(rules.into_iter().map(|uris| (true, uris))) {
            match self.schema(project, is_rules, uris) {
                Compiled::Structure(schema) => validator = validator.schema(schema),
                Compiled::Rules(schema) => validator = validator.rules(schema),
                Compiled::Wrong(message) => problems.push(Problem::warning(source, message)),
            }
        }
        match validator.run(document) {
            Ok(report) => problems.extend(report.problems().iter().map(|problem| Problem {
                uri: source.uri.clone(),
                range: element_range(source, problem.line(), &problem.location(), &problem.message()),
                is_warning: problem.is_hint(),
                code: problem.code().map(str::to_owned),
                message: problem.message(),
            })),
            Err(error) => problems.push(Problem::warning(source, format!("the validation failed: {error}"))),
        }
        problems
    }

    fn schema(&mut self, project: &mut Project, is_rules: bool, uris: Vec<String>) -> Compiled {
        let compiled = match self.schemas.get(&(is_rules, uris.clone())) {
            Some(known) => return known.clone(),
            None => compile(project, is_rules, &uris),
        };
        for uri in &uris {
            self.parts.extend(project.reach(uri).1);
        }
        self.schemas.insert((is_rules, uris), compiled.clone());
        compiled
    }
}

fn compile(project: &mut Project, is_rules: bool, uris: &[String]) -> Compiled {
    let mut documents = Vec::new();
    for uri in uris {
        let Some(source) = project.source(uri) else { continue };
        match parse(&source) {
            Ok(document) => documents.push(document),
            Err(error) => return Compiled::Wrong(format!("the schema {uri} is not well-formed: {error}")),
        }
    }
    let result = match (documents.as_slice(), is_rules) {
        ([], _) => {
            let large = uris.iter().find(|uri| Project::is_too_large(uri));
            let missing = || format!("there is no file {}", uris.join(", "));
            return Compiled::Wrong(
                large.map_or_else(missing, |uri| format!("the file {uri} is too large to be read here")),
            );
        }
        ([rules], true) => {
            let builder = schematron::Schema::builder().resources(resources(project)).max_steps(MAX_STEPS);
            builder.compile(&rules.root()).map(Compiled::Rules)
        }
        _ => {
            let builder = documents.iter().fold(schema_builder(project), |builder, d| builder.schema(d));
            builder.build().map(Compiled::Structure)
        }
    };
    result.unwrap_or_else(|error| Compiled::Wrong(format!("the schema has errors: {error}")))
}

/// Adds the other names in a schema that are not defined: the compiler ends with the first.
fn undefined(parts: &[Rc<Source>], problems: &mut Vec<Problem>) {
    let is_complete = parts.iter().flat_map(|p| &p.parts).all(|uri| parts.iter().any(|p| p.uri == *uri));
    if !is_complete {
        return;
    }
    let definitions = parts.iter().flat_map(|part| names::definitions(part));
    let definitions: HashSet<(names::Kind, String)> = definitions.map(|d| (d.kind, d.key)).collect();
    // Many schemas use its attributes without a location.
    let has_xml = definitions.iter().any(|(_, key)| key.starts_with(&format!("{{{}}}", names::XML)));
    // Nothing says where these can be, so that the compiler looks for them elsewhere.
    let elsewhere: HashSet<String> = parts.iter().flat_map(|part| without_location(part)).collect();
    let mut told: HashSet<(String, Range<usize>)> = problems.iter().map(|p| (p.uri.clone(), p.range.clone())).collect();
    let mut is_found = false;
    for source in parts.iter().filter(|part| part.language == Language::Xsd) {
        for reference in names::references(source) {
            if !has_xml && reference.key.starts_with(&format!("{{{}}}", names::XML)) {
                continue;
            }
            let namespace = reference.key.strip_prefix('{').and_then(|key| key.split_once('}'));
            if namespace.is_some_and(|(uri, _)| elsewhere.contains(uri)) {
                continue;
            }
            let local = reference.key.rsplit('}').next().unwrap_or_default();
            let chameleon = format!("{{}}{local}");
            let is_known = [reference.key.clone(), chameleon].map(|key| definitions.contains(&(reference.kind, key)));
            if is_known != [false, false] {
                continue;
            }
            // The compiler names it with its namespace, and only knows the element.
            let (uri, local) = namespace.unwrap_or(("", &reference.key));
            let name = nimloth::QName::new(Some(uri).filter(|uri| !uri.is_empty()), local);
            let same = format!(" {} is not defined", name.readable());
            let first = problems.iter_mut().find(|p| p.uri == source.uri && p.message.ends_with(&same));
            if let Some(first) = first.filter(|_| !is_found) {
                is_found = true;
                first.range = reference.range.clone();
                told.insert((source.uri.clone(), reference.range.clone()));
            }
            if told.insert((source.uri.clone(), reference.range.clone())) {
                problems.push(Problem {
                    uri: source.uri.clone(),
                    message: format!("src-resolve: '{}' is not defined", source.scan.slice(&reference.range)),
                    range: reference.range,
                    is_warning: false,
                    code: Some("NMLT0006".to_owned()),
                });
            }
        }
    }
}

/// The namespaces that a schema imports without a location.
fn without_location(source: &Source) -> Vec<String> {
    let scan = &source.scan;
    let imports = (0..scan.elements.len()).filter(|i| split(scan.name(*i)).1 == "import" && scan.expanded(*i).0 == XSD);
    let imports = imports.filter(|i| scan.attribute(*i, "schemaLocation").is_none());
    imports.map(|i| scan.value(i, "namespace").unwrap_or_default()).collect()
}

fn schema_builder(project: &Project) -> SchemaBuilder {
    let options = ParseOptions::default().line_numbers(true).max_steps(MAX_STEPS);
    let mut builder = Schema::builder().max_steps(MAX_STEPS);
    let mut open = HashMap::new();
    for source in project.open_documents().iter().filter(|s| s.language == Language::Xsd) {
        if let Ok(document) = parse(source) {
            builder = builder.available(&document);
            open.insert(source.uri.clone(), document);
        }
    }
    // References can have another spelling of a URI.
    builder.resolver(move |uri| {
        if let Some(document) = open.get(&normalized(uri)) {
            return Some(Ok(document.clone()));
        }
        let path = nimloth::uri::file_uri_to_path(uri)?;
        let bytes = std::fs::read(&path).ok()?;
        Some(Document::parse_bytes(&bytes, &options.clone().document_uri(uri.to_owned())))
    })
}

fn check_query(project: &Project, source: &Source) -> Vec<Problem> {
    // A byte order mark is not part of a query. A space in its place keeps the columns.
    let marked = source.text.as_str().strip_prefix('\u{FEFF}').map(|rest| format!(" {rest}"));
    let text = marked.as_deref().unwrap_or(source.text.as_str());
    let builder = xquery::Query::builder().resources(resources(project)).base_uri(&source.uri).max_steps(MAX_STEPS);
    let error = match query::library_namespace(text) {
        None => builder.compile(text).err(),
        // Modules can only be compiled as a part of a query.
        Some(namespace) => {
            let quoted = |text: &str| text.replace('&', "&amp;").replace('"', "\"\"");
            let query = format!("import module \"{}\" at \"{}\"; ()", quoted(&namespace), quoted(&source.uri));
            builder.compile(&query).err()
        }
    };
    let Some(error) = error else { return Vec::new() };
    let module = error.origin().and_then(|o| o.module.as_deref()).map(normalized);
    let Some(module) = module.filter(|module| *module != source.uri) else {
        return vec![Problem::of(&error, source.uri.clone(), place_in(&error, source))];
    };
    // Another module says it itself where it is open. Here it belongs to the import.
    let name = module.rsplit('/').next().unwrap_or_default();
    let range = text.find(name).map_or_else(|| source.text.whole_line(1), |start| start..start + name.len());
    let mut problem = Problem::of(&error, source.uri.clone(), range);
    problem.message = format!("in {name}: {}", problem.message);
    vec![problem]
}

/// The place that an error of a parser names.
fn place_in(error: &Error, source: &Source) -> Range<usize> {
    let Some(place) = error.location() else { return source.text.whole_line(1) };
    let range = source.text.word(place.line, place.column);
    if range.is_empty() {
        // After the end of a line or tag, what is before it can be shown.
        let line = source.text.whole_line(place.line);
        let before = source.text.as_str().get(line.start..range.start).unwrap_or_default();
        return line.start + before.rfind('<').unwrap_or(0)..range.end.max(line.start);
    }
    range
}

/// The message with those of the causes, without the place, which one sees.
fn message(error: &Error) -> String {
    // `xsl:if: ...`
    let text = error.message();
    let shorter = text.split_once(": ").filter(|(start, _)| start.starts_with("xsl:") && !start.contains(' '));
    let mut message = shorter.map_or(text, |(_, rest)| rest).to_owned();
    if error.origin().is_some() && message.ends_with(')') {
        let place = [" (in ", " (at /"].iter().filter_map(|start| message.rfind(start)).max();
        message.truncate(place.unwrap_or(message.len()));
    }
    let mut next = error.cause();
    while let Some(cause) = next {
        if cause.message() != error.message() {
            message.push_str(&format!("\ncaused by: {cause}"));
        }
        next = cause.cause();
    }
    message
}

/// The name of the outermost element.
fn top(source: &Source) -> Range<usize> {
    source.scan.elements.first().map_or(0..0, |e| e.name.clone())
}

/// The place of an error in a stylesheet or schema.
fn range_of(error: &Error, source: &Source) -> Range<usize> {
    let Some((origin, line)) = error.origin().and_then(|o| Some((o, o.line?))) else {
        return if error.location().is_some() { place_in(error, source) } else { top(source) };
    };
    let what = error.message().split(" (at /").next().unwrap_or_default();
    let expression = origin.expression.as_ref();
    expression
        .and_then(|(text, span)| expression_range(source, line, text, *span))
        .unwrap_or_else(|| element_range(source, Some(line), "", what))
}

/// What is in a line: with many errors in one, it is not looked through for each of them.
pub(crate) struct Line {
    /// The elements whose names are in the line.
    elements: Vec<usize>,
    /// The first of them with a local name.
    named: HashMap<String, usize>,
    expressions: OnceCell<Expressions>,
}

#[derive(Default)]
struct Expressions {
    /// The values of attributes and the texts, without references. Of several that are equal, the first one counts.
    whole: HashMap<String, Range<usize>>,
    /// What is in braces in them.
    braced: HashMap<String, Range<usize>>,
    /// Those with braces.
    texts: Vec<(String, Range<usize>)>,
}

impl Line {
    fn new(source: &Source, line: u32) -> Line {
        let line = usize::try_from(line).unwrap_or(usize::MAX);
        let all = &source.scan.elements;
        let first = all.partition_point(|e| source.text.line_of(e.start) + 1 < line);
        let rest = all.iter().enumerate().skip(first);
        let elements = rest.take_while(|(_, e)| source.text.line_of(e.start) + 1 == line).map(|(i, _)| i);
        let elements: Vec<usize> = elements.collect();
        let mut named = HashMap::new();
        for index in &elements {
            named.entry(split(source.scan.name(*index)).1.to_owned()).or_insert(*index);
        }
        Line { elements, named, expressions: OnceCell::new() }
    }

    fn expressions(&self, source: &Source) -> &Expressions {
        self.expressions.get_or_init(|| {
            let scan = &source.scan;
            let mut found = Expressions::default();
            for index in self.elements.iter().copied() {
                let Some(element) = scan.elements.get(index) else { continue };
                // Text can have expressions in braces.
                let first = scan.children(Some(index)).next().and_then(|c| scan.elements.get(c));
                let text = element.content..first.map_or(element.end, |c| c.start);
                for range in element.attributes.iter().map(|a| a.value.clone()).chain([text]) {
                    found.add(unescape(scan.slice(&range)).0, range);
                }
            }
            found
        })
    }
}

impl Expressions {
    fn add(&mut self, text: String, range: Range<usize>) {
        let mut open = Vec::new();
        for (i, c) in text.char_indices() {
            match c {
                '{' => open.push(i + 1),
                '}' => {
                    // Those around others can be long: they are found in the text.
                    if let (Some(start), true) = (open.pop(), open.is_empty()) {
                        let inner = text.get(start..i).unwrap_or_default();
                        self.braced.entry(inner.to_owned()).or_insert_with(|| range.clone());
                    }
                }
                _ => {}
            }
        }
        if text.contains('{') {
            self.texts.push((text.clone(), range.clone()));
        }
        self.whole.entry(text).or_insert(range);
    }
}

fn line_of(source: &Source, line: u32) -> Rc<Line> {
    let mut lines = source.lines.borrow_mut();
    Rc::clone(lines.entry(line).or_insert_with(|| Rc::new(Line::new(source, line))))
}

/// Where an expression is that belongs to an element in a line.
fn expression_range(source: &Source, line: u32, expression: &str, span: Option<Span>) -> Option<Range<usize>> {
    let scan = &source.scan;
    let line = line_of(source, line);
    let known = line.expressions(source);
    let braces = format!("{{{expression}}}");
    let exact = known.whole.get(expression);
    let range = exact.or_else(|| known.braced.get(expression));
    let range =
        range.or_else(|| known.texts.iter().find(|(text, _)| text.contains(&braces)).map(|(_, range)| range))?;
    let (text, offsets) = unescape(scan.slice(range));
    let start = if exact.is_some() { 0 } else { text.find(&braces)? + 1 };
    let used = expression.trim_end().len();
    let (from, to) = match span {
        // At the end of the expression there is nothing to show but its last character.
        Some(span) if span.start >= used => {
            (expression.trim_end().char_indices().next_back().map_or(0, |(i, _)| i), used)
        }
        Some(span) => {
            let least = word_length(expression.get(span.start..).unwrap_or_default());
            (span.start, span.end.max(span.start + least).min(expression.len()))
        }
        None => (0, expression.len()),
    };
    let place = |i: usize| offsets.get(start + i).map(|offset| range.start + offset);
    Some(place(from)?..place(to)?)
}

/// The name of an element in a line, or of an attribute that the message names. `path` ends with the element.
fn element_range(source: &Source, line: Option<u32>, path: &str, message: &str) -> Range<usize> {
    let scan = &source.scan;
    let Some(line) = line else { return top(source) };
    // Paths have steps such as `Q{uri}name[1]`, and messages begin with the element: `<xsl:if>`, `xsl:if: ...`.
    let step = path.rsplit('/').next().unwrap_or_default().split('[').next().unwrap_or_default();
    let local = split(step.rsplit('}').next().unwrap_or_default()).1;
    let word = message.trim_start_matches('<');
    let word = word.get(..word_length(word)).unwrap_or_default().trim_end_matches(':');
    let known = line_of(source, line);
    let named = |wanted: &str| known.named.get(wanted).copied();
    let found = named(local).or_else(|| named(split(word).1)).or_else(|| known.elements.first().copied());
    let Some(element) = found.and_then(|i| scan.elements.get(i)) else {
        return source.text.whole_line(usize::try_from(line).unwrap_or(usize::MAX));
    };
    let after = message.split_once("attribute ").and_then(|(_, rest)| rest.split(' ').next());
    let quoted: Vec<&str> = message.split('\'').skip(1).step_by(2).chain(after).collect();
    let named = element.attributes.iter().find(|a| quoted.contains(&scan.slice(&a.name))).map(|a| &a.name);
    let missing = message.split_once(" is not defined").and_then(|(start, _)| start.rsplit([' ', '}']).next());
    let is_shown = |a: &&Attribute| {
        let value = scan.slice(&a.value);
        quoted.contains(&value) || missing.is_some_and(|missing| split(missing).1 == split(value).1)
    };
    let valued = || element.attributes.iter().find(is_shown).map(|a| &a.value).filter(|value| !value.is_empty());
    named.or_else(valued).unwrap_or(&element.name).clone()
}
