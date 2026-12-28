//! Stylesheet modules after the static phase (XSLT 3.0 §3.13, §4.3): without
//! comments, whitespace and the parts that `use-when` excludes, and with the
//! values of shadow attributes.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::chars::{is_ncname, is_xml_whitespace, trim_xml_whitespace};
use nimloth_xdm::{Error, ErrorCategory, Node, NodeKind, Origin, QName, Result, XmlVersion, namespaces};
use nimloth_xpath::PreparedContext;

/// The XSLT namespace.
pub(crate) const XSL: &str = "http://www.w3.org/1999/XSL/Transform";

/// A static error in the stylesheet.
pub(crate) fn error(code: &str, message: impl Into<String>) -> Error {
    Error::new(code, message)
}

/// What elements inherit from the elements around them.
pub(crate) struct Scope {
    /// Namespaces by prefix, `""` for the default namespace.
    pub namespaces: Arc<HashMap<String, String>>,
    pub base: Option<String>,
    /// The version of XML that expressions follow.
    pub xml_version: XmlVersion,
    /// The effective version, in hundredths.
    pub version: u32,
    pub xpath_namespace: Option<String>,
    /// The default collation, if it is not the codepoint collation.
    pub collation: Option<String>,
    pub default_mode: Option<QName>,
    /// Whether `default-validation` is `preserve`.
    pub preserve: bool,
    pub expand_text: bool,
    pub excluded: Arc<HashSet<String>>,
    pub extensions: Arc<HashSet<String>>,
    /// Which global variables some names mean here, or that they mean none (see [`crate::ORIGIN`]).
    pub variables: Option<Rc<HashMap<QName, Option<QName>>>>,
    /// The context for compiling expressions.
    pub prepared: OnceCell<Rc<PreparedContext>>,
}

impl Scope {
    /// The scope around the outermost element of a module.
    pub fn outermost(base: Option<String>, xml_version: XmlVersion) -> Self {
        Self {
            namespaces: Arc::default(),
            base,
            xml_version,
            version: 300,
            xpath_namespace: None,
            collation: None,
            default_mode: None,
            preserve: false,
            expand_text: false,
            excluded: Arc::default(),
            extensions: Arc::default(),
            variables: None,
            prepared: OnceCell::new(),
        }
    }

    pub fn copy(&self) -> Self {
        Self {
            namespaces: Arc::clone(&self.namespaces),
            base: self.base.clone(),
            xml_version: self.xml_version,
            version: self.version,
            xpath_namespace: self.xpath_namespace.clone(),
            collation: self.collation.clone(),
            default_mode: self.default_mode.clone(),
            preserve: self.preserve,
            expand_text: self.expand_text,
            excluded: Arc::clone(&self.excluded),
            extensions: Arc::clone(&self.extensions),
            variables: self.variables.clone(),
            prepared: OnceCell::new(),
        }
    }

    /// Whether both say the same, as far as that is quick to see. Then one of them is enough, with one context for
    /// expressions.
    pub fn is_like(&self, other: &Scope) -> bool {
        Arc::ptr_eq(&self.namespaces, &other.namespaces)
            && Arc::ptr_eq(&self.excluded, &other.excluded)
            && Arc::ptr_eq(&self.extensions, &other.extensions)
            && (self.variables.is_none() && other.variables.is_none())
            && self.version == other.version
            && self.xml_version == other.xml_version
            && self.preserve == other.preserve
            && self.expand_text == other.expand_text
            && self.default_mode == other.default_mode
            && self.xpath_namespace == other.xpath_namespace
            && self.collation == other.collation
            && self.base == other.base
    }

    /// Whether unknown constructs are tolerated (§3.10).
    pub fn is_forwards(&self) -> bool {
        self.version > 300
    }

    /// Whether the rules of XSLT 1.0 apply (§3.9).
    pub fn is_backwards(&self) -> bool {
        self.version < 200
    }

    /// The URI of a prefix; `""` is the default namespace.
    pub fn namespace(&self, prefix: &str) -> Option<&str> {
        match prefix {
            "xml" => Some(namespaces::XML),
            _ => self.namespaces.get(prefix).map(String::as_str).filter(|u| !u.is_empty()),
        }
    }

    /// Expands an EQName. Without prefix the name is in no namespace.
    pub fn qname(&self, name: &str, code: &str) -> Result<QName> {
        expand(name, code, &|prefix| self.namespace(prefix).map(str::to_owned))
    }
}

/// Expands an EQName, with no namespace for names without prefix.
pub(crate) fn expand(name: &str, code: &str, resolve: &dyn Fn(&str) -> Option<String>) -> Result<QName> {
    let name = trim_xml_whitespace(name);
    let invalid = || error(code, format!("'{name}' is not a valid name"));
    if let Some(rest) = name.strip_prefix("Q{") {
        let (uri, local) = rest.split_once('}').ok_or_else(invalid)?;
        let uri = nimloth_xdm::chars::collapse_whitespace(uri);
        if !is_ncname(local) || uri.contains('{') {
            return Err(invalid());
        }
        return Ok(QName::new(Some(uri.as_str()).filter(|u| !u.is_empty()), local));
    }
    match name.split_once(':') {
        None if is_ncname(name) => Ok(QName::local(name)),
        Some((prefix, local)) if is_ncname(prefix) && is_ncname(local) => {
            let uri = resolve(prefix).ok_or_else(|| {
                let code = if code == "XTSE0020" { "XTSE0280" } else { code };
                error(code, format!("namespace prefix '{prefix}' is not declared"))
            })?;
            Ok(QName::with_prefix(Some(prefix), Some(&uri), local))
        }
        _ => Err(invalid()),
    }
}

/// An element of a stylesheet.
pub(crate) struct Elem {
    pub name: QName,
    /// Attributes without shadow attributes.
    pub attributes: Vec<(QName, String)>,
    pub children: Vec<Child>,
    pub scope: Rc<Scope>,
    /// The element in the stylesheet document.
    pub node: Node,
}

/// A child of an element.
pub(crate) enum Child {
    Elem(Rc<Elem>),
    Text(String),
}

/// The URI of the document with an element.
fn module(node: &Node) -> Option<Cow<'_, str>> {
    match node.attribute(Some(crate::ORIGIN), "module") {
        Some(module) => Some(Cow::Owned(module.string_value())),
        None => node.document().document_uri().map(Cow::Borrowed),
    }
}

/// How messages call an element.
fn describe(name: &QName) -> String {
    match name.namespace() == Some(XSL) {
        true => format!("xsl:{}", name.local_name()),
        false => format!("<{}>", name.lexical()),
    }
}

/// Where an element is, for messages.
pub(crate) fn origin(node: &Node) -> Origin {
    Origin { module: module(node).map(Arc::from), line: node.line(), expression: None }
}

/// Adds the position in the stylesheet to the message of an error, which can be one in an expression.
pub(crate) fn locate_at(error: Error, node: &Node, expression: Option<&str>) -> Error {
    if error.origin().is_some() || matches!(error.category(), ErrorCategory::Limit) {
        return error;
    }
    let message = match node.name() {
        Some(name) if !error.message().contains("xsl:") => format!("{} (in {})", error.message(), describe(name)),
        _ => error.message().to_owned(),
    };
    let expression = expression.map(|text| (Arc::from(text), error.span()));
    Error::custom(error.code().clone(), message).with_origin(&Arc::new(Origin { expression, ..origin(node) }))
}

impl Elem {
    /// The URI of the document with the element.
    pub fn module(&self) -> Option<Cow<'_, str>> {
        module(&self.node)
    }

    /// The local name, if this is an element of XSLT.
    pub fn xsl(&self) -> Option<&str> {
        (self.name.namespace() == Some(XSL)).then(|| self.name.local_name())
    }

    pub fn is(&self, name: &str) -> bool {
        self.xsl() == Some(name)
    }

    /// The value of an attribute without namespace.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(n, _)| n.is(None, name)).map(|(_, v)| v.as_str())
    }

    /// The value of an attribute that must be there.
    pub fn required(&self, name: &str) -> Result<&str> {
        self.attr(name).ok_or_else(|| self.error("XTSE0010", format!("the attribute '{name}' is missing")))
    }

    /// A boolean attribute, which has been checked already.
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.attr(name).and_then(crate::syntax::boolean)
    }

    pub fn elements(&self) -> impl Iterator<Item = &Rc<Elem>> {
        self.children.iter().filter_map(|c| match c {
            Child::Elem(e) => Some(e),
            Child::Text(_) => None,
        })
    }

    /// How messages call the element.
    pub fn describe(&self) -> String {
        describe(&self.name)
    }

    pub fn error(&self, code: &str, message: impl AsRef<str>) -> Error {
        error(code, format!("{}: {}", self.describe(), message.as_ref())).with_origin(&Arc::new(self.origin()))
    }

    /// Where the element is, for messages.
    pub fn origin(&self) -> Origin {
        origin(&self.node)
    }

    /// Expands the name in an attribute.
    pub fn qname(&self, value: &str) -> Result<QName> {
        self.name_or(value, "XTSE0020")
    }

    /// The same with another code for what is no name.
    pub fn name_or(&self, value: &str, code: &str) -> Result<QName> {
        self.scope.qname(value, code).map_err(|e| locate_at(e, &self.node, None))
    }

    /// Expands the name of a mode, which cannot be in a reserved namespace (§5.1.3).
    pub fn mode_name(&self, value: &str, code: &str) -> Result<QName> {
        let name = self.name_or(value, code)?;
        if name.namespace().is_some_and(|n| crate::compile::RESERVED.contains(&n)) {
            return Err(self.error("XTSE0080", format!("the namespace of '{}' is reserved", name.lexical())));
        }
        Ok(name)
    }

    /// Expands the names in an attribute.
    pub fn qnames(&self, value: &str) -> Result<Vec<QName>> {
        value.split_ascii_whitespace().map(|n| self.qname(n)).collect()
    }
}

/// Whether whitespace-only text in this element never counts (§4.3).
fn ignores_whitespace(name: &str) -> bool {
    matches!(
        name,
        "accumulator"
            | "analyze-string"
            | "apply-imports"
            | "apply-templates"
            | "attribute-set"
            | "call-template"
            | "character-map"
            | "choose"
            | "evaluate"
            | "fork"
            | "merge"
            | "merge-source"
            | "mode"
            | "next-iteration"
            | "next-match"
            | "override"
            | "package"
            | "stylesheet"
            | "transform"
            | "use-package"
    )
}

/// A child node of a stylesheet element that counts.
pub(crate) enum Content {
    Elem(Node),
    Text(String),
}

/// The children of a stylesheet element without comments, processing
/// instructions and the whitespace that does not count.
pub(crate) fn content(parent: &Node, preserve: bool) -> Vec<Content> {
    let is_xsl = |node: &Node, names: &[&str]| {
        node.name().is_some_and(|n| n.namespace() == Some(XSL) && names.contains(&n.local_name()))
    };
    let parent_xsl = parent.name().filter(|n| n.namespace() == Some(XSL)).map(QName::local_name);
    let mut out: Vec<Content> = Vec::new();
    for child in parent.children() {
        match child.kind() {
            NodeKind::Element => out.push(Content::Elem(child)),
            NodeKind::Text => match out.last_mut() {
                Some(Content::Text(text)) => text.push_str(&child.string_value()),
                _ => out.push(Content::Text(child.string_value())),
            },
            _ => {}
        }
    }
    if parent_xsl == Some("text") {
        return out;
    }
    let ignored = parent_xsl.is_some_and(ignores_whitespace);
    let mut keep = Vec::with_capacity(out.len());
    for (i, item) in out.iter().enumerate() {
        keep.push(match item {
            Content::Text(text) if text.chars().all(is_xml_whitespace) => {
                let after = matches!(out.get(i + 1), Some(Content::Elem(e))
                    if is_xsl(e, &["param", "sort", "context-item", "on-completion"]));
                let before = matches!(i.checked_sub(1).and_then(|i| out.get(i)), Some(Content::Elem(e))
                    if is_xsl(e, &["catch", "on-completion"]));
                preserve && !ignored && !after && !before
            }
            _ => true,
        });
    }
    let mut keep = keep.into_iter();
    out.retain(|_| keep.next().unwrap_or(true));
    out
}
