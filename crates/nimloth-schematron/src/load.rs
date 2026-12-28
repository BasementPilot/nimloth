//! The elements of schema documents, with inclusions in place.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::Resources;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{Error, NimlothCode, Node, NodeKind, Origin, Result, WorkBudget, chars, namespaces, uri};

use crate::NAMESPACE;

/// How deeply documents can include others, and abstract rules extend others.
const MAX_DEPTH: usize = 64;
/// How many elements a schema can have with everything that it includes, so
/// that a few documents which include each other several times do not fill the
/// memory.
const MAX_ELEMENTS: usize = 500_000;

/// An error in the schema at a node.
pub(crate) fn invalid(node: &Node, message: impl Into<String>) -> Error {
    Error::nimloth(NimlothCode::InvalidSchema, message).with_origin(&place(node))
}

pub(crate) fn place(node: &Node) -> Arc<Origin> {
    Arc::new(Origin { module: node.root().document_uri().map(Arc::from), line: node.line(), expression: None })
}

/// What is being included, to find inclusions in themselves.
struct Trail {
    key: String,
    depth: usize,
    above: Option<Rc<Trail>>,
}

/// How many bytes the values of parameters can add to a schema: it takes few characters to repeat a long value often.
const MAX_REPLACED: usize = 10_000_000;

/// The values of the parameters of an abstract pattern.
#[derive(Clone, Default)]
pub(crate) struct Parameters {
    values: Rc<Vec<(String, String)>>,
    /// How many bytes the values of all parameters of the schema added so far.
    replaced: Rc<Cell<usize>>,
}

impl Parameters {
    /// Replaces `$name` in a text. Once there is too much of it, nothing is added any more, which
    /// [`Parameters::check`] reports.
    pub fn replace(&self, text: &str) -> String {
        let used = self.replaced.get();
        let (out, added) = substitute(text, &self.values, MAX_REPLACED.saturating_sub(used));
        self.replaced.set(used.saturating_add(added));
        out
    }

    /// An error if the values were too long together.
    pub fn check(&self) -> Result<()> {
        if self.replaced.get() > MAX_REPLACED {
            return Err(Error::limit(format!(
                "the parameters of abstract patterns add more than {MAX_REPLACED} bytes to the schema"
            )));
        }
        Ok(())
    }
}

/// An element of a schema where it is used.
#[derive(Clone)]
pub(crate) struct Elem {
    pub node: Node,
    trail: Option<Rc<Trail>>,
    pub parameters: Parameters,
}

impl Elem {
    pub fn new(node: Node) -> Self {
        Self { node, trail: None, parameters: Parameters::default() }
    }

    /// Another element at the same place.
    pub fn at(&self, node: Node) -> Self {
        Self { node, ..self.clone() }
    }

    /// The local name of an element of Schematron.
    pub fn name(&self) -> Option<&str> {
        self.node.name().filter(|n| n.namespace() == Some(NAMESPACE)).map(|n| n.local_name())
    }

    /// The name for messages.
    pub fn shown(&self) -> String {
        self.node.name().map(|n| n.lexical()).unwrap_or_default()
    }

    pub fn attribute(&self, name: &str) -> Option<String> {
        self.node.attribute(None, name).map(|a| a.string_value())
    }

    /// An attribute that must be there.
    pub fn required(&self, name: &str) -> Result<String> {
        self.attribute(name).ok_or_else(|| self.invalid(format!("<{}> needs the attribute '{name}'", self.shown())))
    }

    /// An attribute in which parameters of abstract patterns are replaced.
    pub fn expression(&self, name: &str) -> Option<String> {
        self.attribute(name).map(|value| self.parameters.replace(&value))
    }

    pub fn invalid(&self, message: impl Into<String>) -> Error {
        invalid(&self.node, message)
    }

    /// The same element with the parameters of a pattern.
    pub fn with_parameters(&self, values: Vec<(String, String)>) -> Self {
        let parameters = Parameters { values: Rc::new(values), replaced: Rc::clone(&self.parameters.replaced) };
        Self { parameters, ..self.clone() }
    }

    /// An element that is used in the place of this one.
    pub fn follow(&self, key: String, target: Node) -> Result<Elem> {
        let mut above = self.trail.as_ref();
        while let Some(trail) = above {
            if trail.key == key {
                return Err(self.invalid(format!("{key} contains itself")));
            }
            above = trail.above.as_ref();
        }
        let depth = self.trail.as_ref().map_or(0, |t| t.depth) + 1;
        if depth > MAX_DEPTH {
            return Err(Error::limit_of(
                nimloth_xdm::LimitKind::Depth,
                format!("more than {MAX_DEPTH} inclusions in each other"),
            ));
        }
        let trail = Some(Rc::new(Trail { key, depth, above: self.trail.clone() }));
        Ok(Elem { node: target, trail, parameters: self.parameters.clone() })
    }
}

/// Replaces `$name` by the values of parameters, in one pass. Longer names that
/// begin like a parameter stay. Returns the size of the values as well, which are not there any more after `max`.
fn substitute(text: &str, parameters: &[(String, String)], max: usize) -> (String, usize) {
    if parameters.is_empty() || !text.contains('$') {
        return (text.to_owned(), 0);
    }
    let mut added = 0usize;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('$') {
        let (before, from) = rest.split_at(i);
        out.push_str(before);
        let after = from.get(1..).unwrap_or_default();
        let length = after.find(|c| !chars::is_ncname_char(c)).unwrap_or(after.len());
        let (name, next) = after.split_at(length);
        match parameters.iter().find(|(known, _)| known == name) {
            Some((_, value)) => {
                added = added.saturating_add(value.len());
                if added > max {
                    break;
                }
                out.push_str(value);
            }
            None => {
                out.push('$');
                out.push_str(name);
            }
        }
        rest = next;
    }
    if added <= max {
        out.push_str(rest);
    }
    (out, added)
}

/// Reads the documents of a schema.
pub(crate) struct Loader {
    resources: Arc<Resources>,
    budget: WorkBudget,
    documents: HashMap<String, Node>,
    elements: usize,
}

impl Loader {
    pub fn new(resources: Arc<Resources>, budget: WorkBudget) -> Self {
        Self { resources, budget, documents: HashMap::new(), elements: 0 }
    }

    /// The elements in an element, where `include` and `extends` with `href`
    /// are replaced by what they stand for.
    pub fn children(&mut self, parent: &Elem) -> Result<Vec<Elem>> {
        let mut out = Vec::new();
        self.collect(parent, &mut out)?;
        Ok(out)
    }

    /// Calls itself at most [`MAX_DEPTH`] times.
    fn collect(&mut self, parent: &Elem, out: &mut Vec<Elem>) -> Result<()> {
        for node in parent.node.children().filter(|n| n.kind() == NodeKind::Element) {
            self.count()?;
            let mut child = parent.at(node);
            while child.name() == Some("include") {
                let href = child.required("href")?;
                child = self.target(&child, &href)?;
            }
            if child.name() == Some("extends") {
                if let Some(href) = child.attribute("href") {
                    if child.attribute("rule").is_some() {
                        return Err(child.invalid("<extends> has either 'href' or 'rule'"));
                    }
                    let target = self.target(&child, &href)?;
                    let fits = match parent.name() {
                        Some("schema" | "library") => matches!(target.name(), Some("schema" | "library")),
                        name => target.name() == name,
                    };
                    if !fits {
                        let message = format!("<{}> cannot be extended by <{}>", parent.shown(), target.shown());
                        return Err(child.invalid(message));
                    }
                    self.collect(&target, out)?;
                    continue;
                }
            }
            out.push(child);
        }
        Ok(())
    }

    fn count(&mut self) -> Result<()> {
        self.budget.spend(1)?;
        self.elements += 1;
        if self.elements > MAX_ELEMENTS {
            return Err(Error::limit(format!("the schema has more than {MAX_ELEMENTS} elements")));
        }
        Ok(())
    }

    /// The element that a reference leads to.
    fn target(&mut self, from: &Elem, href: &str) -> Result<Elem> {
        let (location, fragment) = match href.split_once('#') {
            Some((location, fragment)) => (location, Some(fragment).filter(|f| !f.is_empty())),
            None => (href, None),
        };
        let own = from.node.root();
        let (root, uri) = if location.is_empty() {
            let uri = own.document_uri().unwrap_or_default().to_owned();
            (own, uri)
        } else {
            let uri = match from.node.base_uri() {
                Some(base) => uri::resolve(&base, location),
                None => uri::is_absolute(location).then(|| location.to_owned()),
            };
            let uri = uri.ok_or_else(|| from.invalid(format!("there is no base URI for '{href}'")))?;
            match own.document_uri() == Some(uri.as_str()) {
                true => (own, uri),
                false => (self.document(from, &uri)?, uri),
            }
        };
        let found = match fragment {
            None => root.children().find(|n| n.kind() == NodeKind::Element),
            Some(id) => root.axis_within(Axis::Descendant, &self.budget)?.find(|n| {
                let is = |a: Option<Node>| a.is_some_and(|a| a.string_value() == id);
                n.kind() == NodeKind::Element
                    && (is(n.attribute(None, "id")) || is(n.attribute(Some(namespaces::XML), "id")))
            }),
        };
        let found = found.ok_or_else(|| from.invalid(format!("'{href}' leads to no element")))?;
        let key = match fragment {
            Some(fragment) => format!("{uri}#{fragment}"),
            None => uri,
        };
        from.follow(key, found)
    }

    fn document(&mut self, from: &Elem, uri: &str) -> Result<Node> {
        if let Some(known) = self.documents.get(uri) {
            return Ok(known.clone());
        }
        let root = match self.resources.document(uri) {
            Some(root) => root,
            None => {
                let unread = |reason: String| {
                    // That of a file says so itself.
                    let is_whole = reason.starts_with("cannot read ");
                    let message = if is_whole { reason } else { format!("cannot read {uri}: {reason}") };
                    Error::nimloth(NimlothCode::Resource, message).with_origin(&place(&from.node))
                };
                let bytes = self.resources.bytes_within(uri, &self.budget)?;
                let bytes = bytes.ok_or_else(|| unread("there is no such resource, or no permission".to_owned()))?;
                let bytes = bytes.map_err(unread)?;
                let options = self.resources.parse_options().document_uri(uri.to_owned()).line_numbers(true);
                let document = self.resources.parse(&bytes, &options, &self.budget);
                document.map_err(|e| e.in_document(uri))?.root()
            }
        };
        self.documents.insert(uri.to_owned(), root.clone());
        Ok(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitution() {
        let parameters = [("a".to_owned(), "x/$b".to_owned()), ("b".to_owned(), "y".to_owned())];
        for (text, expected) in [
            ("$a", "x/$b"),
            ("count($a/$b) > $ab", "count(x/$b/y) > $ab"),
            ("$a-b $a.c $b:z", "$a-b $a.c y:z"),
            ("100 $", "100 $"),
            ("\u{d7}$a\u{d7}", "\u{d7}x/$b\u{d7}"),
        ] {
            assert_eq!(substitute(text, &parameters, 100).0, expected);
        }
        assert_eq!(substitute("$a", &[], 0), ("$a".to_owned(), 0));
        assert_eq!(substitute("$b.$b.", &parameters, 0), ("$b.$b.".to_owned(), 0));
        assert_eq!(substitute("$b/$b/$b", &parameters, 3).1, 3);
        assert_eq!(substitute("$b/$b/$b", &parameters, 2).1, 3);
    }
}
