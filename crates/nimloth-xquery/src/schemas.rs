//! Schema imports (XQuery 3.1 §4.11).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use nimloth_functions::Resources;
use nimloth_xdm::{Document, Error, NodeKind, Result, WorkBudget, namespaces, uri};
use nimloth_xpath::ast::query::Import;
use nimloth_xsd::Schema;

use crate::options::is_limit;

/// The schemas of a query. Equal imports share theirs.
pub(crate) struct Schemas<'a> {
    pub registered: &'a [Document],
    pub resources: &'a Arc<Resources>,
    pub budget: &'a WorkBudget,
    /// The schemas with the documents that they are made from.
    pub loaded: RefCell<Vec<(Vec<u64>, Schema)>>,
    /// The documents that were read, by their URI.
    pub parsed: RefCell<HashMap<String, Document>>,
}

impl Schemas<'_> {
    /// The schema for the imports of a module.
    pub fn load(&self, imports: &[Import], base: Option<&str>) -> Result<Option<Schema>> {
        let (mut documents, mut fallbacks) = (Vec::new(), Vec::new());
        for import in imports {
            let found = self.find(import, base, &mut fallbacks).map_err(|e| e.with_span(import.span))?;
            documents.extend(found);
        }
        if documents.is_empty() && fallbacks.is_empty() {
            return Ok(None);
        }
        let key: Vec<u64> = documents.iter().chain(&fallbacks).map(Document::id).collect();
        if let Some((_, schema)) = self.loaded.borrow().iter().find(|(k, _)| *k == key) {
            return Ok(Some(schema.clone()));
        }
        let mut builder = Schema::builder();
        for document in &documents {
            builder = builder.schema(document);
        }
        for document in self.registered {
            builder = builder.available(document);
        }
        for document in &fallbacks {
            builder = builder.fallback(document);
        }
        let resources = Arc::clone(self.resources);
        let schema = builder
            .resolver(move |uri| {
                resources.document(uri).map(|n| n.document().clone()).map(Ok).or_else(|| {
                    let bytes = resources.bytes(uri)?;
                    Some(parse(&resources, uri, bytes, &WorkBudget::unlimited()))
                })
            })
            .build_within(self.budget)
            .map_err(|e| if is_limit(&e) { e } else { invalid(&e) })?;
        self.loaded.borrow_mut().push((key, schema.clone()));
        Ok(Some(schema))
    }

    /// The documents that an import stands for, or one for `fallbacks` that every processor knows.
    fn find(&self, import: &Import, base: Option<&str>, fallbacks: &mut Vec<Document>) -> Result<Vec<Document>> {
        let mut found: Vec<Document> = Vec::new();
        for location in &import.locations {
            let absolute = base.and_then(|base| uri::resolve(base, location)).unwrap_or_else(|| location.to_string());
            let document = match self.at(&absolute).or_else(|| self.at(location)) {
                Some(Ok(document)) => document,
                // The location is only a hint.
                Some(Err(e)) if e.is("XQST0059") => continue,
                Some(Err(e)) => return Err(if is_limit(&e) { e } else { invalid(&e) }),
                None => continue,
            };
            if target(&document).unwrap_or_default() != *import.namespace {
                let message = format!("the schema '{location}' has another target namespace");
                return Err(Error::new("XQST0059", message));
            }
            if found.iter().all(|d| d.id() != document.id()) {
                found.push(document);
            }
        }
        if found.is_empty() {
            let fits = |d: &&Document| target(d).unwrap_or_default() == *import.namespace;
            found.extend(self.registered.iter().filter(fits).cloned());
        }
        if found.is_empty() {
            if let Some(document) = nimloth_xsd::known_schema(&import.namespace)? {
                fallbacks.push(document);
                return Ok(found);
            }
        }
        // The built-in types are always there.
        if found.is_empty() && *import.namespace != *namespaces::XS {
            let message = format!("there is no schema for the namespace '{}'", import.namespace);
            return Err(Error::new("XQST0059", message));
        }
        Ok(found)
    }

    /// The schema document at a URI.
    fn at(&self, uri: &str) -> Option<Result<Document>> {
        let registered = self.registered.iter().find(|d| d.document_uri() == Some(uri));
        if let Some(document) = registered {
            return Some(Ok(document.clone()));
        }
        if let Some(node) = self.resources.document(uri) {
            return Some(Ok(node.document().clone()));
        }
        if let Some(document) = self.parsed.borrow().get(uri) {
            return Some(Ok(document.clone()));
        }
        let parsed = parse(self.resources, uri, self.resources.bytes(uri)?, self.budget);
        if let Ok(document) = &parsed {
            self.parsed.borrow_mut().insert(uri.to_owned(), document.clone());
        }
        Some(parsed)
    }
}

/// An import without a valid schema (§4.11).
fn invalid(error: &Error) -> Error {
    // Two schemas, or two documents of one, that define the same component.
    let twice = error.message().starts_with("sch-props-correct.2");
    let code = if twice { "XQST0035" } else { "XQST0012" };
    Error::new(code, format!("the schema is not valid: {}", error.message())).with_cause(error.clone())
}

fn parse(
    resources: &Resources,
    uri: &str,
    bytes: std::result::Result<Vec<u8>, String>,
    budget: &WorkBudget,
) -> Result<Document> {
    let bytes = bytes.map_err(|e| Error::new("XQST0059", e))?;
    let options = resources.parse_options().document_uri(uri.to_owned());
    nimloth_xml::parse_document_within(&bytes, &options, budget).map_err(|e| e.in_document(uri))
}

/// The target namespace of a schema document.
fn target(document: &Document) -> Option<String> {
    let root = document.root().children().find(|n| n.kind() == NodeKind::Element)?;
    root.attribute(None, "targetNamespace").map(|a| a.string_value())
}
