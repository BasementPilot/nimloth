//! The XML representation of schemas (XSD 1.1 Part 1, Appendix A): which
//! elements, attributes and attribute values a schema document may have.
//!
//! This stands in for validating schema documents against the schema for
//! schema documents, before any component is built from them.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use nimloth_functions::SchemaPattern;
use nimloth_xdm::atomic::cast_from_str;
use nimloth_xdm::chars::{collapse_whitespace, is_ncname, is_qname, is_xml_whitespace};
use nimloth_xdm::{AtomicType, Error, NimlothCode, Node, NodeKind, Origin, Result, namespaces};

/// The error for an invalid schema; `rule` names the violated constraint.
pub(crate) fn schema_error(rule: &str, message: impl AsRef<str>, node: &Node) -> Error {
    let message = format!("{rule}: {} (at {})", message.as_ref(), describe_path(node));
    Error::nimloth(NimlothCode::InvalidSchema, message).with_origin(&origin(node))
}

/// A fixed limit that `node` has reached.
pub(crate) fn limit_at(error: &Error, node: &Node) -> Error {
    Error::limit(format!("{} (at {})", error.message(), describe_path(node))).with_origin(&origin(node))
}

fn origin(node: &Node) -> Arc<Origin> {
    let module = node.document().document_uri().map(Arc::from);
    Arc::new(Origin { module, line: node.line(), expression: None })
}

/// The path of an element for messages, with the names of components.
pub(crate) fn describe_path(node: &Node) -> String {
    let mut steps = Vec::new();
    let mut current = Some(node.clone());
    while let Some(n) = current {
        if n.kind() == NodeKind::Element {
            let lexical = n.name().map(|q| q.lexical()).unwrap_or_default();
            let label = match n.attribute(None, "name") {
                Some(a) => format!("{lexical}[@name='{}']", a.string_value()),
                None => lexical,
            };
            steps.push(label);
        }
        current = n.parent();
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

/// Whether `node` is the schema element `xs:local`.
pub(crate) fn is_schema_element(node: &Node, local: &str) -> bool {
    node.name().is_some_and(|n| n.is(Some(namespaces::XS), local))
}

/// The local name of a schema element.
pub(crate) fn local(node: &Node) -> String {
    node.name().map(|n| n.local_name().to_owned()).unwrap_or_default()
}

/// The child elements in the schema namespace, without annotations.
pub(crate) fn schema_children(node: &Node) -> Vec<Node> {
    node.children()
        .filter(|c| {
            c.name().is_some_and(|n| n.namespace() == Some(namespaces::XS) && n.local_name() != "annotation")
                && c.kind() == NodeKind::Element
        })
        .collect()
}

/// A facet of a restriction that is not known: an element of another namespace.
pub(crate) fn unknown_facet(restriction: &Node) -> Option<Node> {
    let is_other =
        |n: &Node| n.kind() == NodeKind::Element && n.name().is_some_and(|n| n.namespace() != Some(namespaces::XS));
    restriction.children().find(is_other)
}

/// The same for a simple type with all types that are defined in it.
pub(crate) fn unknown_facet_in(simple_type: &Node) -> Option<Node> {
    let mut open = vec![simple_type.clone()];
    while let Some(node) = open.pop() {
        if is_schema_element(&node, "restriction") {
            if let Some(facet) = unknown_facet(&node) {
                return Some(facet);
            }
        }
        let is_part = |n: &Node| ["simpleType", "restriction", "list", "union"].iter().any(|p| is_schema_element(n, p));
        open.extend(node.children().filter(is_part));
    }
    None
}

const FACETS: &str = "(minExclusive|minInclusive|maxExclusive|maxInclusive|totalDigits|fractionDigits|length|minLength|maxLength|enumeration|whiteSpace|pattern|assertion|explicitTimezone|OTHER)*";
const ATTRIBUTES: &str = "(attribute|attributeGroup)*,anyAttribute?";
const GROUPS: &str = "(group|all|choice|sequence)?";
const DEFINITIONS: &str = "(simpleType|complexType|group|attributeGroup|element|attribute|notation)";

/// The content model of an element, in a DTD-like notation.
fn content_model(node: &Node) -> Option<String> {
    let name = local(node);
    let parent = node.parent().filter(|p| p.kind() == NodeKind::Element).map(|p| local(&p)).unwrap_or_default();
    let top = matches!(parent.as_str(), "schema" | "redefine" | "override");
    Some(match name.as_str() {
        "schema" => format!(
            "(include|import|redefine|override|annotation)*,(defaultOpenContent,annotation*)?,({DEFINITIONS},annotation*)*"
        ),
        "redefine" => "(annotation|simpleType|complexType|group|attributeGroup)*".to_owned(),
        "override" => format!("annotation?,{DEFINITIONS}*"),
        "include" | "import" | "notation" | "any" | "anyAttribute" | "selector" | "field" | "assert" | "assertion"
        | "minExclusive" | "minInclusive" | "maxExclusive" | "maxInclusive" | "totalDigits" | "fractionDigits"
        | "length" | "minLength" | "maxLength" | "enumeration" | "whiteSpace" | "pattern" | "explicitTimezone" => {
            "annotation?".to_owned()
        }
        "annotation" => "(appinfo|documentation)*".to_owned(),
        "simpleType" => "annotation?,(restriction|list|union)".to_owned(),
        "restriction" if parent == "simpleType" => format!("annotation?,simpleType?,{FACETS}"),
        "restriction" if parent == "simpleContent" => {
            format!("annotation?,(simpleType?,{FACETS}),{ATTRIBUTES},assert*")
        }
        "extension" if parent == "simpleContent" => format!("annotation?,{ATTRIBUTES},assert*"),
        // Unlike the summary in §3.4.2.3, the schema for schema documents
        // requires a model group after openContent in a restriction.
        "restriction" => {
            format!("annotation?,(openContent?,(group|all|choice|sequence))?,{ATTRIBUTES},assert*")
        }
        "extension" => format!("annotation?,openContent?,{GROUPS},{ATTRIBUTES},assert*"),
        "complexType" => {
            format!("annotation?,(simpleContent|complexContent|(openContent?,{GROUPS},{ATTRIBUTES},assert*))")
        }
        "simpleContent" | "complexContent" => "annotation?,(restriction|extension)".to_owned(),
        "openContent" => "annotation?,any?".to_owned(),
        "defaultOpenContent" => "annotation?,any".to_owned(),
        "group" if top => "annotation?,(all|choice|sequence)".to_owned(),
        "group" => "annotation?".to_owned(),
        "attributeGroup" if top => format!("annotation?,{ATTRIBUTES}"),
        "attributeGroup" => "annotation?".to_owned(),
        "all" => "annotation?,(element|any|group)*".to_owned(),
        "choice" | "sequence" => "annotation?,(element|group|choice|sequence|any)*".to_owned(),
        "element" => "annotation?,(simpleType|complexType)?,alternative*,(unique|key|keyref)*".to_owned(),
        "alternative" => "annotation?,(simpleType|complexType)?".to_owned(),
        "attribute" | "list" => "annotation?,simpleType?".to_owned(),
        "union" => "annotation?,simpleType*".to_owned(),
        "unique" | "key" | "keyref" => "annotation?,(selector,field+)?".to_owned(),
        _ => return None,
    })
}

/// Kinds of attribute values.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Text,
    NcName,
    QName,
    QNames,
    Boolean,
    Count,
    CountOrUnbounded,
    ZeroOrOne,
    OneOf(&'static [&'static str]),
    /// `#all` or a list of the given words.
    AllOrSome(&'static [&'static str]),
}

const DERIVATIONS: &[&str] = &["extension", "restriction", "list", "union"];

/// The allowed attributes of a schema element: name, kind, required.
fn attributes_of(node: &Node) -> Vec<(&'static str, Kind, bool)> {
    use Kind::*;
    let name = local(node);
    let parent = node.parent().filter(|p| p.kind() == NodeKind::Element).map(|p| local(&p)).unwrap_or_default();
    let top = matches!(parent.as_str(), "schema" | "redefine" | "override");
    let form = ("form", OneOf(&["qualified", "unqualified"]), false);
    let occurs = [("minOccurs", Count, false), ("maxOccurs", CountOrUnbounded, false)];
    let default_ns = ("xpathDefaultNamespace", Text, false);
    let process = ("processContents", OneOf(&["strict", "lax", "skip"]), false);
    let mut out: Vec<(&'static str, Kind, bool)> = match name.as_str() {
        "schema" => vec![
            ("targetNamespace", Text, false),
            ("version", Text, false),
            ("finalDefault", AllOrSome(DERIVATIONS), false),
            ("blockDefault", AllOrSome(&["extension", "restriction", "substitution"]), false),
            ("attributeFormDefault", OneOf(&["qualified", "unqualified"]), false),
            ("elementFormDefault", OneOf(&["qualified", "unqualified"]), false),
            ("defaultAttributes", QName, false),
            default_ns,
        ],
        "include" | "redefine" | "override" => vec![("schemaLocation", Text, true)],
        "import" => vec![("namespace", Text, false), ("schemaLocation", Text, false)],
        "annotation" => vec![],
        "notation" => vec![("name", NcName, true), ("public", Text, false), ("system", Text, false)],
        "simpleType" if top => vec![("name", NcName, true), ("final", AllOrSome(DERIVATIONS), false)],
        "simpleType" => vec![],
        "restriction" if parent == "simpleType" => vec![("base", QName, false)],
        "restriction" | "extension" => vec![("base", QName, true)],
        "list" => vec![("itemType", QName, false)],
        "union" => vec![("memberTypes", QNames, false)],
        "complexType" => {
            let mut v = vec![("mixed", Boolean, false), ("defaultAttributesApply", Boolean, false)];
            if top {
                v.extend([
                    ("name", NcName, true),
                    ("abstract", Boolean, false),
                    ("final", AllOrSome(&["extension", "restriction"]), false),
                    ("block", AllOrSome(&["extension", "restriction"]), false),
                ]);
            }
            v
        }
        "simpleContent" => vec![],
        "complexContent" => vec![("mixed", Boolean, false)],
        "openContent" => vec![("mode", OneOf(&["none", "interleave", "suffix"]), false)],
        "defaultOpenContent" => {
            vec![("appliesToEmpty", Boolean, false), ("mode", OneOf(&["interleave", "suffix"]), false)]
        }
        "group" if top => vec![("name", NcName, true)],
        "attributeGroup" if top => vec![("name", NcName, true)],
        "group" => {
            let mut v = vec![("ref", QName, true)];
            v.extend(occurs);
            v
        }
        "attributeGroup" => vec![("ref", QName, true)],
        "all" | "choice" | "sequence" if parent == "group" => vec![],
        "all" => vec![("minOccurs", ZeroOrOne, false), ("maxOccurs", ZeroOrOne, false)],
        "choice" | "sequence" => occurs.to_vec(),
        "any" | "anyAttribute" => {
            let mut v =
                vec![("namespace", Text, false), ("notNamespace", Text, false), ("notQName", Text, false), process];
            if name == "any" && !matches!(parent.as_str(), "openContent" | "defaultOpenContent") {
                v.extend(occurs);
            }
            v
        }
        "element" => {
            let mut v = vec![
                ("name", NcName, top),
                ("type", QName, false),
                ("default", Text, false),
                ("fixed", Text, false),
                ("nillable", Boolean, false),
                ("block", AllOrSome(&["extension", "restriction", "substitution"]), false),
            ];
            if top {
                v.extend([
                    ("substitutionGroup", QNames, false),
                    ("abstract", Boolean, false),
                    ("final", AllOrSome(&["extension", "restriction"]), false),
                ]);
            } else {
                v.extend([("ref", QName, false), form, ("targetNamespace", Text, false)]);
                v.extend(occurs);
            }
            v
        }
        "alternative" => vec![("test", Text, false), ("type", QName, false), default_ns],
        "attribute" => {
            let mut v = vec![
                ("name", NcName, top),
                ("type", QName, false),
                ("default", Text, false),
                ("fixed", Text, false),
                ("inheritable", Boolean, false),
            ];
            if !top {
                v.extend([
                    ("ref", QName, false),
                    ("use", OneOf(&["optional", "prohibited", "required"]), false),
                    form,
                    ("targetNamespace", Text, false),
                ]);
            }
            v
        }
        "unique" | "key" => vec![("name", NcName, false), ("ref", QName, false)],
        "keyref" => vec![("name", NcName, false), ("ref", QName, false), ("refer", QName, false)],
        "selector" | "field" => vec![("xpath", Text, true), default_ns],
        "assert" | "assertion" => vec![("test", Text, false), default_ns],
        "enumeration" | "pattern" => vec![("value", Text, true)],
        "whiteSpace" => {
            vec![("value", OneOf(&["preserve", "replace", "collapse"]), true), ("fixed", Boolean, false)]
        }
        "explicitTimezone" => {
            vec![("value", OneOf(&["optional", "required", "prohibited"]), true), ("fixed", Boolean, false)]
        }
        "totalDigits" | "fractionDigits" | "length" | "minLength" | "maxLength" => {
            vec![("value", Count, true), ("fixed", Boolean, false)]
        }
        "minInclusive" | "minExclusive" | "maxInclusive" | "maxExclusive" => {
            vec![("value", Text, true), ("fixed", Boolean, false)]
        }
        _ => vec![],
    };
    if matches!(name.as_str(), "appinfo" | "documentation") {
        return vec![("source", Text, false)];
    }
    out.push(("id", NcName, false));
    out
}

fn is_count(text: &str) -> bool {
    let digits = text.strip_prefix('+').unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// `-0` is a valid xs:nonNegativeInteger as well.
fn is_negative_zero(text: &str) -> bool {
    text.strip_prefix('-').is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b == b'0'))
}

fn is_valid(kind: Kind, value: &str) -> bool {
    match kind {
        Kind::Text => true,
        Kind::NcName => is_ncname(value),
        Kind::QName => is_qname(value),
        Kind::QNames => value.split(' ').all(is_qname) || value.is_empty(),
        Kind::Boolean => matches!(value, "true" | "false" | "1" | "0"),
        Kind::Count => is_count(value) || is_negative_zero(value),
        Kind::CountOrUnbounded => value == "unbounded" || is_count(value) || is_negative_zero(value),
        Kind::ZeroOrOne => {
            is_negative_zero(value) || is_count(value) && matches!(value.trim_start_matches(['+', '0']), "" | "1")
        }
        Kind::OneOf(words) => words.contains(&value),
        Kind::AllOrSome(words) => value == "#all" || value.is_empty() || value.split(' ').all(|w| words.contains(&w)),
    }
}

fn check_attributes(node: &Node) -> Result<()> {
    let allowed = attributes_of(node);
    for attribute in node.attributes() {
        let Some(name) = attribute.name() else { continue };
        match name.namespace() {
            None => {}
            Some(namespaces::XS) => {
                return Err(schema_error("s4s-att-not-allowed", format!("attribute {name} is not allowed"), node));
            }
            // The schema for schema documents imports the declaration of
            // `xml:lang`: a language or nothing.
            Some(namespaces::XML) if name.local_name() == "lang" => {
                let value = attribute.string_value();
                if !value.is_empty() && cast_from_str(&value, AtomicType::Language).is_err() {
                    let message = format!("'{value}' is not a valid value of attribute 'xml:lang'");
                    return Err(schema_error("s4s-att-invalid-value", message, node));
                }
                continue;
            }
            Some(_) => continue,
        }
        let Some((_, kind, _)) = allowed.iter().find(|(n, _, _)| *n == name.local_name()) else {
            let message = format!("attribute '{}' is not allowed here", name.local_name());
            return Err(schema_error("s4s-att-not-allowed", message, node));
        };
        let value = attribute.string_value();
        if !is_valid(*kind, &collapse_whitespace(&value)) {
            let message = format!("'{value}' is not a valid value of attribute '{}'", name.local_name());
            return Err(schema_error("s4s-att-invalid-value", message, node));
        }
    }
    if let Some((name, _, _)) = allowed.iter().find(|(n, _, required)| *required && node.attribute(None, n).is_none()) {
        return Err(schema_error("s4s-att-must-appear", format!("attribute '{name}' is missing"), node));
    }
    Ok(())
}

/// The character that stands for an element in a content model pattern.
fn symbol(name: &str) -> Option<char> {
    const NAMES: &[&str] = &[
        "include",
        "import",
        "redefine",
        "override",
        "annotation",
        "defaultOpenContent",
        "simpleType",
        "complexType",
        "group",
        "attributeGroup",
        "element",
        "attribute",
        "notation",
        "appinfo",
        "documentation",
        "restriction",
        "list",
        "union",
        "extension",
        "minExclusive",
        "minInclusive",
        "maxExclusive",
        "maxInclusive",
        "totalDigits",
        "fractionDigits",
        "length",
        "minLength",
        "maxLength",
        "enumeration",
        "whiteSpace",
        "pattern",
        "assertion",
        "explicitTimezone",
        "OTHER",
        "anyAttribute",
        "all",
        "choice",
        "sequence",
        "assert",
        "simpleContent",
        "complexContent",
        "openContent",
        "any",
        "alternative",
        "unique",
        "key",
        "keyref",
        "selector",
        "field",
    ];
    let index = NAMES.iter().position(|n| *n == name)?;
    char::from_u32(0x4E00 + index as u32)
}

fn compiled_model(model: &str) -> Result<Arc<SchemaPattern>> {
    static CACHE: Mutex<Option<HashMap<String, Arc<SchemaPattern>>>> = Mutex::new(None);
    if let Ok(mut cache) = CACHE.lock() {
        let cache = cache.get_or_insert_with(HashMap::new);
        if let Some(p) = cache.get(model) {
            return Ok(Arc::clone(p));
        }
        let mut pattern = String::new();
        let mut word = String::new();
        for c in model.chars().chain([',']) {
            if c.is_ascii_alphabetic() {
                word.push(c);
                continue;
            }
            pattern.extend(symbol(&word));
            word.clear();
            if c != ',' {
                pattern.push(c);
            }
        }
        let compiled = Arc::new(SchemaPattern::new(&pattern)?);
        cache.insert(model.to_owned(), Arc::clone(&compiled));
        return Ok(compiled);
    }
    Err(Error::limit("the schema grammar cache is unavailable"))
}

fn check_children(node: &Node) -> Result<()> {
    let Some(model) = content_model(node) else {
        return Err(schema_error("s4s-elt-invalid", format!("unknown schema element {}", local(node)), node));
    };
    let mut children = String::new();
    for child in node.children() {
        match child.kind() {
            NodeKind::Text if child.string_value().chars().all(is_xml_whitespace) => {}
            NodeKind::Text => return Err(schema_error("s4s-elt-character", "text is not allowed here", node)),
            NodeKind::Element => {
                let name = child.name().cloned();
                let c = match name.as_ref().map(|n| (n.namespace(), n.local_name())) {
                    // Facets of implementations are in other namespaces (Structures §3.16.2, `##other`).
                    None | Some((None, _) | (Some(namespaces::XS), "OTHER")) => None,
                    Some((Some(namespaces::XS), local)) => symbol(local),
                    Some(_) => symbol("OTHER"),
                };
                let Some(c) = c else {
                    let message = format!("unexpected element {}", local(&child));
                    return Err(schema_error("s4s-elt-invalid-content", message, node));
                };
                children.push(c);
            }
            _ => {}
        }
    }
    if !compiled_model(&model)?.matches(&children)? {
        let names: Vec<String> = node.children().filter(|c| c.name().is_some()).map(|c| local(&c)).collect();
        let found = if names.is_empty() { "nothing".to_owned() } else { names.join(", ") };
        let message = format!("the children of {} are not in the required form (found: {found})", local(node));
        return Err(schema_error("s4s-elt-must-match", message, node));
    }
    Ok(())
}

/// Checks a whole schema document.
pub(crate) fn check_document(schema: &Node) -> Result<()> {
    let mut ids = HashSet::new();
    let mut pending = vec![schema.clone()];
    while let Some(node) = pending.pop() {
        check_attributes(&node)?;
        if let Some(id) = node.attribute(None, "id") {
            if !ids.insert(collapse_whitespace(&id.string_value())) {
                return Err(schema_error("s4s-id", format!("the id '{}' is not unique", id.string_value()), &node));
            }
        }
        if matches!(local(&node).as_str(), "appinfo" | "documentation") {
            // These contain anything.
            continue;
        }
        check_children(&node)?;
        pending.extend(node.children().filter(|c| {
            c.kind() == NodeKind::Element && c.name().is_some_and(|n| n.namespace() == Some(namespaces::XS))
        }));
    }
    Ok(())
}
