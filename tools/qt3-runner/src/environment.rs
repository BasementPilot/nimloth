//! QT3 test environments: source documents, parameters and namespaces.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use pegnix::{Document, Item, Node, Sequence, XPath};

use crate::catalog::{attr, children};

/// A resolved environment.
#[derive(Clone, Default)]
pub struct Environment {
    pub context_item: Option<Item>,
    pub variables: Vec<(String, Sequence)>,
    pub namespaces: Vec<(String, String)>,
    pub default_element_namespace: Option<String>,
    pub static_base_uri: Option<String>,
    /// Set when the environment needs a feature Pegnix lacks.
    pub unsupported: Option<String>,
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
            .or_insert_with(|| Document::from_file(path).map_err(|e| e.to_string()))
            .clone()
    }
}

fn evaluate_select(select: &str) -> Result<Sequence, String> {
    XPath::compile(select)
        .and_then(|e| e.evaluate_without_context())
        .map_err(|e| format!("cannot evaluate environment expression '{select}': {e}"))
}

/// Builds an environment from an `<environment>` element.
pub fn load(node: &Node, directory: &Path, cache: &mut DocumentCache) -> Environment {
    let mut env = Environment::default();
    for unsupported in ["schema", "collation", "resource", "decimal-format"] {
        if children(node, unsupported).next().is_some() {
            env.unsupported = Some(format!("environment uses <{unsupported}>"));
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
            // Documents only reachable through fn:doc are not supported yet.
            _ => {}
        }
    }
    for param in children(node, "param") {
        let (Some(name), Some(select)) = (attr(&param, "name"), attr(&param, "select")) else {
            continue;
        };
        match evaluate_select(&select) {
            Ok(v) => env.variables.push((name, v)),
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
    env
}
