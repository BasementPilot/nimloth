//! Environments: the documents, schemas, packages and parameters of a test.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use nimloth::{
    Document, Error, Item, Node, ParseOptions, QName, Resources, RootMode, Schema, Sequence, ValidationOptions, XPath,
    uri,
};

use crate::catalog::{attr, child, elements, file_uri, is, local_name, namespaces, qname, read};

/// What an environment says. Those of a test case add to the ones that it
/// refers to.
#[derive(Clone, Default)]
pub struct Environment {
    /// The principal stylesheet or package.
    pub stylesheet: Option<String>,
    pub packages: Vec<Package>,
    pub schemas: Vec<Document>,
    /// The global context item, and whether it must be streamed.
    pub item: Option<Item>,
    /// Whether the source says which stylesheet to use.
    pub defines_stylesheet: bool,
    pub parameters: Vec<Parameter>,
    pub documents: Vec<(String, Document)>,
    /// Those of them that can be read while they are processed, by URI.
    pub files: Vec<(String, PathBuf)>,
    /// The URI of the source, if it is one of these.
    pub source_uri: Option<String>,
    pub texts: Vec<(String, Vec<u8>)>,
    pub collections: Vec<(Option<String>, Vec<Item>)>,
    pub unsupported: Option<String>,
}

#[derive(Clone)]
pub struct Package {
    pub file: String,
}

#[derive(Clone)]
pub struct Parameter {
    pub name: QName,
    pub value: Sequence,
    pub is_static: bool,
    pub tunnel: bool,
}

/// Evaluates an expression in the catalog.
pub fn evaluate(node: &Node, expression: &str, item: Option<&Item>, base: &str) -> Result<Sequence, Error> {
    let mut builder = XPath::builder().base_uri(base);
    for (prefix, uri) in namespaces(node) {
        if !prefix.is_empty() && prefix != "xml" {
            builder = builder.namespace(&prefix, &uri)?;
        }
    }
    let compiled = builder.compile(expression)?;
    let mut resources = Resources::new();
    resources.allow_file_access(true);
    resources.set_entity_resolver(crate::catalog::resolver());
    let mut evaluation = compiled.context().resources(Arc::new(resources));
    if let Some(item) = item {
        evaluation = evaluation.item(item.clone());
    }
    evaluation.evaluate()
}

/// The element that a fragment identifier of a collection stands for.
fn with_id(document: &Document, id: &str) -> Result<Node, String> {
    let found = XPath::builder()
        .variable("id")
        .and_then(|b| b.compile("id($id)"))
        .and_then(|compiled| compiled.context().item(Item::Node(document.root())).variable("id", id)?.evaluate());
    let node = found.ok().and_then(|found| found.first().and_then(|i| i.as_node().cloned()));
    node.ok_or_else(|| format!("there is no element with the ID {id}"))
}

/// A `param` element.
pub fn parameter(node: &Node, base: &str) -> Result<Parameter, String> {
    let name = attr(node, "name").unwrap_or_default();
    let value = match (attr(node, "select"), attr(node, "source")) {
        (Some(select), _) => {
            evaluate(node, &select, None, base).map_err(|e| format!("cannot evaluate parameter {name}: {e}"))?
        }
        (None, Some(source)) => {
            let source = format!("doc('{source}')");
            evaluate(node, &source, None, base).map_err(|e| format!("cannot read parameter {name}: {e}"))?
        }
        (None, None) => Sequence::empty(),
    };
    // The value that the caller gives has the type that the test says.
    let value = match attr(node, "as").as_deref() {
        Some("xs:string") if value.len() == 1 => value
            .iter()
            .filter_map(nimloth::Item::as_atomic)
            .map(|a| nimloth::AtomicValue::string(a.string_value()))
            .map(nimloth::Item::Atomic)
            .collect(),
        _ => value,
    };
    Ok(Parameter {
        name: qname(node, &name),
        value,
        is_static: is(node, "static", "yes"),
        tunnel: is(node, "tunnel", "yes"),
    })
}

impl Environment {
    /// Adds what an `environment` element, or a `test` element, contains.
    pub fn add(&mut self, node: &Node, directory: &Path, base: &str) {
        if let Err(reason) = self.load(node, directory, base) {
            self.unsupported = Some(reason);
        }
    }

    fn load(&mut self, node: &Node, directory: &Path, base: &str) -> Result<(), String> {
        for element in elements(node).filter(|e| local_name(e) == "schema") {
            if let Some(file) = attr(&element, "file") {
                let document =
                    read(&directory.join(&file)).map_err(|e| format!("cannot read the schema {file}: {e}"))?;
                self.schemas.push(document);
            }
        }
        for element in elements(node) {
            let file = attr(&element, "file");
            match local_name(&element).as_str() {
                "stylesheet" if !is(&element, "role", "secondary") => {
                    self.stylesheet = file;
                }
                "package" => {
                    let file = file.unwrap_or_default();
                    if is(&element, "role", "secondary") {
                        self.packages.push(Package { file });
                    } else {
                        self.stylesheet = Some(file);
                    }
                }
                "source" => self.source(&element, directory, base)?,
                "resource" => {
                    let uri = attr(&element, "uri").or(file.clone()).unwrap_or_default();
                    let path = directory.join(file.unwrap_or_default());
                    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                    self.texts.push((absolute(&uri, base), bytes));
                }
                "collection" => {
                    let mut items = Vec::new();
                    for source in elements(&element) {
                        let (document, uri) = self.document(&source, directory, base)?;
                        let file = attr(&source, "file").unwrap_or_default();
                        items.push(Item::Node(match file.split_once('#') {
                            Some((_, id)) => with_id(&document, id)?,
                            None => document.root(),
                        }));
                        self.documents.extend(uri.map(|uri| (uri, document)));
                    }
                    let uri = attr(&element, "uri").filter(|u| !u.is_empty()).map(|u| absolute(&u, base));
                    self.collections.push((uri, items));
                }
                "param" => self.parameters.push(parameter(&element, base)?),
                "context-item" => {
                    self.item = match attr(&element, "select") {
                        Some(select) => {
                            evaluate(&element, &select, None, base).map_err(|e| e.to_string())?.first().cloned()
                        }
                        None => None,
                    };
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn document(&self, element: &Node, directory: &Path, base: &str) -> Result<(Document, Option<String>), String> {
        let file = attr(element, "file");
        let uri = attr(element, "uri").map(|u| absolute(&u, base));
        let xinclude = is(element, "xinclude", "true");
        let document = match (&file, child(element, "content")) {
            (Some(file), _) => {
                let path = directory.join(file.split('#').next().unwrap_or_default());
                let place = file_uri(&path);
                let options = ParseOptions {
                    resolver: crate::catalog::resolver(),
                    document_uri: Some(uri.clone().unwrap_or(place)),
                    xinclude,
                    skip_element_whitespace: true,
                    ..ParseOptions::default()
                };
                read_large(&path, &options)
            }
            (None, Some(content)) => {
                let options = ParseOptions {
                    resolver: crate::catalog::resolver(),
                    xinclude,
                    skip_element_whitespace: true,
                    ..ParseOptions::default()
                };
                let options = ParseOptions { document_uri: uri.clone(), ..options };
                let options = ParseOptions { base_uri: Some(base.to_owned()), ..options };
                Document::parse_with(content.string_value().trim_start(), &options)
            }
            (None, None) => return Err("a source without file and content".to_owned()),
        };
        let document = document.map_err(|e| format!("cannot read the source {}: {e}", file.unwrap_or_default()))?;
        let mode = match attr(element, "validation").as_deref() {
            Some("strict") => RootMode::Strict,
            Some("lax") => RootMode::Lax,
            // The document says where its schema is.
            None if has_location(&document) => RootMode::Lax,
            _ => return Ok((document, uri)),
        };
        let mut builder = Schema::builder().allow_file_access();
        for schema in &self.schemas {
            builder = builder.schema(schema);
        }
        let schema = builder.located_by(&document).build().map_err(|e| format!("cannot build the schema: {e}"))?;
        let options = ValidationOptions { root: mode, ..ValidationOptions::default() };
        let valid = schema.assess(&document, &options).and_then(nimloth::Validation::into_document);
        Ok((valid.map_err(|e| format!("the source is not valid: {e}"))?, uri))
    }

    fn source(&mut self, element: &Node, directory: &Path, base: &str) -> Result<(), String> {
        let is_context = is(element, "role", ".");
        // Files that cannot be parsed may be part of the test.
        let (document, uri) = match self.document(element, directory, base) {
            Ok(result) => result,
            Err(_) if !is_context => return Ok(()),
            Err(e) => return Err(e),
        };
        let path = attr(element, "file").filter(|f| !f.contains('#')).map(|f| directory.join(f));
        let as_it_is = !is(element, "xinclude", "true") && !document.as_xdm().is_typed();
        let path = path.filter(|_| as_it_is);
        if let Some(path) = &path {
            let uri = uri.clone().unwrap_or_else(|| file_uri(path));
            if is_context && attr(element, "select").is_none() {
                self.source_uri = Some(uri.clone());
            }
            self.files.push((uri, path.clone()));
        }
        if is_context {
            self.defines_stylesheet = is(element, "defines-stylesheet", "true");
            let item = Item::Node(document.root());
            self.item = match attr(element, "select") {
                Some(select) => {
                    evaluate(element, &select, Some(&item), base).map_err(|e| e.to_string())?.first().cloned()
                }
                None => Some(item),
            };
        }
        if let Some(uri) = uri {
            self.documents.push((uri, document));
        }
        Ok(())
    }

    /// What stylesheets and transformations can read.
    pub fn resources(&self, streaming: bool) -> Resources {
        let mut resources = Resources::new();
        resources.allow_file_access(true);
        // The results of the suite are those without this white space (§4.4.2).
        resources.set_skip_element_whitespace(true);
        resources.set_entity_resolver(crate::catalog::resolver());
        for (uri, path) in self.files.iter().filter(|_| streaming) {
            let path = path.clone();
            resources.add_reader(uri, move || Ok(Box::new(std::fs::File::open(&path)?)));
        }
        let streamed = |uri: &String| streaming && self.files.iter().any(|(u, _)| u == uri);
        for (uri, document) in self.documents.iter().filter(|(uri, _)| !streamed(uri)) {
            resources.add_document(uri, document.as_xdm().clone());
        }
        for (uri, text) in &self.texts {
            resources.add_text(uri, text.clone());
        }
        for (uri, items) in &self.collections {
            resources.add_collection(uri.as_deref(), items.clone());
        }
        resources
    }
}

thread_local! {
    /// The last large document: many tests in a row use the same one.
    #[allow(clippy::missing_const_for_thread_local, reason = "it is const")]
    static LARGE: std::cell::RefCell<Option<(Option<String>, Document)>> = const { std::cell::RefCell::new(None) };
}

fn read_large(path: &Path, options: &ParseOptions) -> Result<Document, Error> {
    let is_large = std::fs::metadata(path).is_ok_and(|m| m.len() > 1 << 20);
    let known = LARGE.with_borrow(|large| large.clone().filter(|(uri, _)| *uri == options.document_uri));
    if let Some((_, document)) = known.filter(|_| is_large) {
        return Ok(document);
    }
    let document = Document::from_file_with(path, options)?;
    if is_large {
        LARGE.set(Some((options.document_uri.clone(), document.clone())));
    }
    Ok(document)
}

fn absolute(reference: &str, base: &str) -> String {
    if uri::is_absolute(reference) {
        return reference.to_owned();
    }
    uri::resolve(base, reference).unwrap_or_else(|| reference.to_owned())
}

/// Whether the outermost element says where its schema is.
fn has_location(document: &Document) -> bool {
    const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
    document.root().children().any(|e| {
        e.attribute(Some(XSI), "schemaLocation").is_some()
            || e.attribute(Some(XSI), "noNamespaceSchemaLocation").is_some()
    })
}
