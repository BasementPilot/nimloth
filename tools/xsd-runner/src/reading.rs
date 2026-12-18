//! Validation of the documents of the suite while they are read, compared with
//! that of documents in memory (`--streaming`).

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nimloth::{Document, DocumentReader, Error, Node, NodeEvent, NodeKind, NodeSource, Schema, StreamedDocument};
use nimloth_xdm::WorkBudget;
use nimloth_xdm::node::construct::XSLT;
use nimloth_xsd::{NodeValidation, ValidationCodes};

use crate::entities;

const CODES: ValidationCodes = ValidationCodes {
    invalid: "INVALID",
    undeclared: "UNDECLARED",
    typed_root: true,
    document: "DOCUMENT",
    ids: "IDS",
};

fn open(path: &Path, from: u64) -> std::io::Result<Box<dyn Read + Send>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(from))?;
    Ok(Box::new(BufReader::new(file)))
}

/// Events from a list, and then those of a source.
struct Later {
    first: std::vec::IntoIter<NodeEvent>,
    rest: Box<dyn NodeSource>,
}

impl NodeSource for Later {
    fn next_event(&mut self) -> Result<Option<NodeEvent>, Error> {
        match self.first.next() {
            Some(event) => Ok(Some(event)),
            None => self.rest.next_event(),
        }
    }

    fn unparsed_entities(&self) -> Vec<(String, nimloth_xdm::UnparsedEntity)> {
        self.rest.unparsed_entities()
    }
}

/// The document in memory after it was validated as it was read. After `pause`
/// events the rest is read again from there.
fn streamed(schema: &Schema, path: &Path, uri: &str, how: &NodeValidation, pause: usize) -> Result<Document, Error> {
    let failed = |e: std::io::Error| Error::new("IO", e.to_string());
    let again: PathBuf = path.to_owned();
    let options = nimloth::ParseOptions { document_uri: Some(uri.to_owned()), ..entities::options() };
    let reader = DocumentReader::new(open(path, 0).map_err(failed)?, &options)?
        .reopening(Arc::new(move |from| open(&again, from)));
    let budget = WorkBudget::unlimited();
    let mut source: Box<dyn NodeSource> =
        Box::new(schema.as_xsd().validate_source(Box::new(reader), Some(uri), how, &CODES, &budget)?);
    let mut first = Vec::new();
    while first.len() < pause {
        let Some(event) = source.next_event()? else { break };
        first.push(event);
    }
    if let Some(place) = source.checkpoint() {
        // What comes after the place must not matter.
        for _ in 0..pause {
            if !matches!(source.next_event(), Ok(Some(_))) {
                break;
            }
        }
        source = place.resume()?;
    }
    let streamed = StreamedDocument::open(Box::new(Later { first: first.into_iter(), rest: source }), Some(uri), None)?;
    let root = streamed.root().clone();
    root.keep();
    streamed.check()?;
    Ok(Document::from(root.children().next().unwrap_or(root).document().clone()))
}

/// What there is to know about a node.
fn describe(node: &Node) -> String {
    let name = node.name().map(|n| (n.prefix().map(str::to_owned), n.clone()));
    let ty = node.type_annotation().map(|t| t.describe());
    let value =
        if matches!(node.kind(), NodeKind::Document | NodeKind::Element) { String::new() } else { node.string_value() };
    let typed = node.typed_value().map_err(|e| e.code().lexical());
    let typed = if node.kind() == NodeKind::Document { Ok(Vec::new()) } else { typed };
    format!(
        "{:?} {name:?} {ty:?} {:?} {:?} {:?} {value:?} {typed:?} {:?} {:?}",
        node.kind(),
        node.is_nilled(),
        node.is_id(),
        node.is_idrefs(),
        node.namespace_declarations(),
        node.base_uri()
    )
}

/// The first difference between two documents.
fn difference(a: &Node, b: &Node) -> Option<String> {
    let mut open = vec![(a.clone(), b.clone())];
    while let Some((a, b)) = open.pop() {
        let (left, right) = (describe(&a), describe(&b));
        if left != right {
            return Some(format!("{left} instead of {right}"));
        }
        let content = |n: &Node| n.attributes().chain(n.children()).collect::<Vec<Node>>();
        let (left, right) = (content(&a), content(&b));
        if left.len() != right.len() {
            return Some(format!("{} nodes instead of {} in {}", left.len(), right.len(), describe(&a)));
        }
        open.extend(left.into_iter().zip(right));
    }
    None
}

/// Compares both ways; returns what is different.
pub fn compare(schema: &Schema, path: &Path, document: &Document) -> Result<(), String> {
    let root = document.root();
    let uri = document.as_xdm().document_uri().unwrap_or("http://x/").to_owned();
    for how in [NodeValidation::Strict, NodeValidation::Lax] {
        let expected = schema.as_xsd().validate_node(&root, &how, &CODES, &XSLT, &WorkBudget::unlimited());
        for pause in [0, 1, 7, 50] {
            let found = streamed(schema, path, &uri, &how, pause);
            match (&expected, found) {
                (Ok(expected), Ok(found)) => {
                    if let Some(difference) = difference(&found.root(), expected) {
                        return Err(format!("{how:?} {pause}: {difference}"));
                    }
                }
                (Err(expected), Err(found)) => {
                    // Other violations are found first.
                    let same = expected.code() == found.code() || (is_violation(expected) && is_violation(&found));
                    if !same {
                        return Err(format!("{how:?} {pause}: {found} instead of {expected}"));
                    }
                }
                (Ok(_), Err(found)) => return Err(format!("{how:?} {pause}: {found} instead of a document")),
                (Err(expected), Ok(_)) => return Err(format!("{how:?} {pause}: a document instead of {expected}")),
            }
        }
    }
    Ok(())
}

fn is_violation(error: &Error) -> bool {
    error.is("INVALID") || error.is("IDS")
}
