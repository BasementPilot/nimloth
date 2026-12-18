//! QT3 test environments: source documents, parameters and namespaces.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use nimloth::{Document, Item, Node, RootMode, Schema, Sequence, ValidationOptions, XPath};

use crate::catalog::{attr, children};

/// A resolved environment.
#[derive(Clone, Default)]
pub struct Environment {
    pub context_item: Option<Item>,
    pub variables: Vec<(String, Sequence)>,
    /// The prefixes in their names that no other part of the environment binds.
    pub variable_namespaces: Vec<(String, String)>,
    pub namespaces: Vec<(String, String)>,
    pub default_element_namespace: Option<String>,
    pub static_base_uri: Option<String>,
    /// Text resources (`<resource>`) and documents with a URI (`<source
    /// uri>`), by URI as written (relative URIs are resolved per test).
    pub resources: Vec<(String, Resource)>,
    /// Collections (`None` for the default collection).
    pub collections: Vec<(Option<String>, Vec<Item>)>,
    /// Collation URIs declared by the environment, mapped to supported
    /// collations.
    pub collations_declared: Vec<(String, String)>,
    /// The default collation, if the environment sets one.
    pub default_collation: Option<String>,
    /// Decimal formats as (EQName or `None` for the default, format).
    pub decimal_formats: Vec<(Option<String>, nimloth::DecimalFormat)>,
    /// The in-scope schema definitions.
    pub schema: Option<Schema>,
    /// The schema documents, for queries that import them.
    pub schema_documents: Vec<Document>,
    /// The version of XML that expressions follow.
    pub xml_version: nimloth::XmlVersion,
    /// The default language, if the test needs a certain one.
    pub default_language: Option<String>,
    /// Set when the environment needs a feature Nimloth lacks.
    pub unsupported: Option<String>,
}

/// An external resource of an environment.
#[derive(Clone)]
pub enum Resource {
    /// Raw text bytes (already transcoded to UTF-8 if the environment
    /// states an encoding).
    Text(Vec<u8>),
    /// A parsed document.
    Document(Document),
}

/// Caches parsed source documents by path.
#[derive(Default)]
pub struct DocumentCache {
    documents: HashMap<PathBuf, Result<Document, String>>,
}

impl DocumentCache {
    fn get(&mut self, path: &Path) -> Result<Document, String> {
        self.documents
            .entry(path.to_path_buf())
            .or_insert_with(|| crate::entities::read(path).map_err(|e| e.to_string()))
            .clone()
    }
}

fn evaluate_select(select: &str) -> Result<Sequence, String> {
    XPath::compile(select)
        .and_then(|e| e.evaluate_without_context())
        .map_err(|e| format!("cannot evaluate environment expression '{select}': {e}"))
}

/// The schema that the `<schema>` elements of an environment describe.
/// Those without a file name a namespace that the processor knows.
fn load_schema(node: &Node, directory: &Path) -> Result<Option<Schema>, String> {
    let mut builder = Schema::builder().allow_file_access_with(crate::entities::options());
    let mut any = false;
    for schema in children(node, "schema") {
        if attr(&schema, "xsd-version").is_some_and(|v| v == "1.0") {
            return Err("schema for XSD 1.0 processors only".to_owned());
        }
        let document = match attr(&schema, "file") {
            Some(file) => crate::entities::read(&directory.join(&file)).map_err(|e| format!("schema {file}: {e}"))?,
            None => {
                let uri = attr(&schema, "uri").unwrap_or_default();
                let import = format!(
                    "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:import namespace='{uri}'/></xs:schema>"
                );
                Document::parse(&import).map_err(|e| e.to_string())?
            }
        };
        builder = builder.schema(&document);
        any = true;
    }
    if !any {
        return Ok(None);
    }
    builder.build().map(Some).map_err(|e| format!("schema: {e}"))
}

/// Applies the `validation` attribute of a `<source>`.
fn validated(env: &Environment, source: &Node, document: Document) -> Result<Document, String> {
    let root = match attr(source, "validation").as_deref() {
        Some("strict") => RootMode::Strict,
        Some("lax") => RootMode::Lax,
        _ => return Ok(document),
    };
    let schema = env.schema.as_ref().ok_or("validation without a schema")?;
    let options = ValidationOptions { root, ..ValidationOptions::default() };
    schema.assess(&document, &options).and_then(nimloth::Validation::into_document).map_err(|e| e.to_string())
}

/// Builds an environment from an `<environment>` element.
pub fn load(node: &Node, directory: &Path, cache: &mut DocumentCache) -> Environment {
    let mut env = Environment::default();
    for schema in children(node, "schema") {
        let Some(file) = attr(&schema, "file") else { continue };
        let path = directory.join(file);
        // Malformed schemas are part of error tests.
        if let Ok(document) = crate::entities::read_as(&path, &crate::file_uri(&path)) {
            env.schema_documents.push(document);
        }
    }
    match load_schema(node, directory) {
        Ok(schema) => env.schema = schema,
        Err(reason) => {
            env.unsupported = Some(reason);
            return env;
        }
    }
    for source in children(node, "source") {
        let role = attr(&source, "role");
        let Some(file) = attr(&source, "file") else {
            env.unsupported = Some("source without file".into());
            return env;
        };
        let document = match cache.get(&directory.join(&file)) {
            Ok(d) => d,
            // Malformed documents only reachable through fn:doc are part
            // of error tests: fn:doc reads (and rejects) them itself.
            Err(_) if role.is_none() => continue,
            Err(e) => {
                env.unsupported = Some(format!("source {file}: {e}"));
                return env;
            }
        };
        // Nodes from a document with a URI have it as their base URI.
        let own = attr(&source, "uri").filter(|uri| nimloth::uri::is_absolute(uri));
        let document = match own.and_then(|uri| crate::entities::read_as(&directory.join(&file), &uri).ok()) {
            Some(own) => own,
            None => document,
        };
        let document = match validated(&env, &source, document) {
            Ok(d) => d,
            Err(e) => {
                env.unsupported = Some(format!("source {file}: {e}"));
                return env;
            }
        };
        match role.as_deref() {
            Some(".") => env.context_item = Some(Item::Node(document.root())),
            Some(r) if r.starts_with('$') => {
                env.variables.push((r[1..].to_owned(), Sequence::from(document.root())));
            }
            _ => {}
        }
        if let Some(uri) = attr(&source, "uri") {
            env.resources.push((uri, Resource::Document(document)));
        }
    }
    for resource in children(node, "resource") {
        let (Some(uri), Some(file)) = (attr(&resource, "uri"), attr(&resource, "file")) else {
            continue;
        };
        let bytes = match std::fs::read(directory.join(&file)) {
            Ok(b) => b,
            Err(e) => {
                env.unsupported = Some(format!("resource {file}: {e}"));
                return env;
            }
        };
        // An encoding stated by the environment is external encoding
        // information: transcode to UTF-8.
        let bytes = match attr(&resource, "encoding") {
            Some(enc) if !enc.eq_ignore_ascii_case("utf-8") => match transcode(&bytes, &enc) {
                Some(text) => text.into_bytes(),
                None => {
                    env.unsupported = Some(format!("resource {file}: encoding {enc}"));
                    return env;
                }
            },
            _ => bytes,
        };
        env.resources.push((uri, Resource::Text(bytes)));
    }
    for collection in children(node, "collection") {
        let uri = attr(&collection, "uri").filter(|u| !u.is_empty());
        let mut items = Vec::new();
        for source in children(&collection, "source") {
            let Some(file) = attr(&source, "file") else { continue };
            match cache.get(&directory.join(&file)) {
                Ok(d) => items.push(Item::Node(d.root())),
                Err(e) => {
                    env.unsupported = Some(format!("collection source {file}: {e}"));
                    return env;
                }
            }
        }
        for query in children(&collection, "query") {
            let base = format!("{}/environment", crate::file_uri(directory));
            let mut resources = nimloth::Resources::new();
            resources.allow_file_access(true);
            resources.set_entity_resolver(crate::entities::resolver());
            let result = XPath::builder()
                .base_uri(&base)
                .compile(&query.string_value())
                .and_then(|e| e.context().resources(std::sync::Arc::new(resources)).evaluate());
            match result {
                Ok(v) => items.extend(v.iter().cloned()),
                Err(e) => {
                    env.unsupported = Some(format!("collection query: {e}"));
                    return env;
                }
            }
        }
        env.collections.push((uri, items));
    }
    for param in children(node, "param") {
        let (Some(name), Some(select)) = (attr(&param, "name"), attr(&param, "select")) else {
            continue;
        };
        match evaluate_select(&select) {
            Ok(v) => {
                // A prefix is bound on the element itself.
                if let Some(uri) = name.split_once(':').and_then(|(prefix, _)| param.lookup_namespace(Some(prefix))) {
                    let prefix = name.split(':').next().unwrap_or_default();
                    if env.namespaces.iter().all(|(p, _)| p != prefix) {
                        env.variable_namespaces.push((prefix.to_owned(), uri));
                    }
                }
                env.variables.push((name, v));
            }
            Err(e) => {
                env.unsupported = Some(e);
                return env;
            }
        }
    }
    for item in children(node, "context-item") {
        if let Some(select) = attr(&item, "select") {
            match evaluate_select(&select) {
                Ok(v) => env.context_item = v.first().cloned(),
                Err(e) => env.unsupported = Some(e),
            }
        }
    }
    for ns in children(node, "namespace") {
        match (attr(&ns, "prefix"), attr(&ns, "uri")) {
            (Some(prefix), Some(uri)) if prefix.is_empty() => env.default_element_namespace = Some(uri),
            (Some(prefix), Some(uri)) => env.namespaces.push((prefix, uri)),
            _ => {}
        }
    }
    for base in children(node, "static-base-uri") {
        env.static_base_uri = attr(&base, "uri");
    }
    for collation in children(node, "collation") {
        let Some(uri) = attr(&collation, "uri") else { continue };
        let target = match uri.as_str() {
            // The test suite's case-blind collation.
            "http://www.w3.org/2010/09/qt-fots-catalog/collation/caseblind" => {
                "http://www.w3.org/2013/collation/UCA?strength=secondary".to_owned()
            }
            other => other.to_owned(),
        };
        if attr(&collation, "default").is_some_and(|d| d == "true" || d == "1") {
            env.default_collation = Some(uri.clone());
        }
        env.collations_declared.push((uri, target));
    }
    for df in children(node, "decimal-format") {
        match decimal_format(&df) {
            Ok(f) => env.decimal_formats.push(f),
            Err(e) => {
                env.unsupported = Some(e);
                return env;
            }
        }
    }
    env
}

/// Reads a `<decimal-format>` element; prefixed names are resolved
/// against the element's in-scope namespaces.
fn decimal_format(node: &Node) -> Result<(Option<String>, nimloth::DecimalFormat), String> {
    let mut format = nimloth::DecimalFormat::default();
    let mut name = None;
    for a in node.attributes() {
        let Some(qname) = a.name() else { continue };
        let local = qname.local_name().to_owned();
        let value = a.string_value();
        if local == "name" {
            name = Some(match value.split_once(':') {
                Some((prefix, local)) => {
                    let uri = node.lookup_namespace(Some(prefix)).ok_or("unbound decimal format prefix")?;
                    format!("Q{{{uri}}}{local}")
                }
                None => value,
            });
        } else {
            format.set_property(&local, &value).map_err(|e| format!("decimal format: {e}"))?;
        }
    }
    Ok((name, format))
}

/// Decodes bytes in a single-byte or UTF-16 encoding.
fn transcode(bytes: &[u8], encoding: &str) -> Option<String> {
    match encoding.to_ascii_lowercase().as_str() {
        "iso-8859-1" | "latin1" | "us-ascii" => Some(bytes.iter().map(|b| char::from(*b)).collect()),
        "utf-16" | "utf-16le" | "utf-16be" => {
            let (body, little) = match bytes {
                [0xFF, 0xFE, rest @ ..] => (rest, true),
                [0xFE, 0xFF, rest @ ..] => (rest, false),
                _ => (bytes, encoding.to_ascii_lowercase().ends_with("le")),
            };
            let units: Vec<u16> = body
                .chunks(2)
                .filter(|c| c.len() == 2)
                .map(|c| if little { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
                .collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}
