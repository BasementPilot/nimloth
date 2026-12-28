//! A minimal XML serializer for nodes (XSLT and XQuery Serialization 3.1,
//! XML output method, without indentation or character maps).

use nimloth_xdm::budget::digits_cost;
use nimloth_xdm::chars::is_xml_char;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{Error, Node, NodeKind, Result, WorkBudget, namespaces};

use crate::output::{OutputParams, node_markup};

/// Serializes a node (and its subtree) as XML.
///
/// Namespace declarations in scope at the node are written on the
/// outermost element so that the output is namespace-well-formed.
/// Attribute and namespace nodes are rendered as `name="value"`.
///
/// Controls that only XML 1.1 documents can contain are written as character
/// references, which XML 1.0 does not allow.
pub fn serialize_node(node: &Node) -> String {
    let mut out = String::new();
    match node.kind() {
        NodeKind::Attribute | NodeKind::Namespace => {
            out.push_str(&written_name(node));
            out.push_str("=\"");
            escape_attribute(&node.string_value(), &mut out);
            out.push('"');
        }
        _ => write_node(node, true, &mut out),
    }
    out
}

/// The name of an attribute, or what declares a namespace node: `xmlns:prefix`.
pub(crate) fn written_name(node: &Node) -> String {
    let name = node.name().map(|n| n.lexical()).unwrap_or_default();
    match node.kind() {
        NodeKind::Namespace if name.is_empty() => "xmlns".to_owned(),
        NodeKind::Namespace => format!("xmlns:{name}"),
        _ => name.to_string(),
    }
}

/// A pending serialization step. The traversal uses an explicit stack so
/// that arbitrarily deep documents cannot overflow the call stack.
enum Step {
    Visit(Node, bool),
    Close(String),
}

fn write_node(node: &Node, outermost: bool, out: &mut String) {
    let mut stack = vec![Step::Visit(node.clone(), outermost)];
    while let Some(step) = stack.pop() {
        let (node, outermost) = match step {
            Step::Close(name) => {
                out.push_str("</");
                out.push_str(&name);
                out.push('>');
                continue;
            }
            Step::Visit(node, outermost) => (node, outermost),
        };
        match node.kind() {
            NodeKind::Document => {
                let children: Vec<Node> = node.children().collect();
                stack.extend(children.into_iter().rev().map(|c| Step::Visit(c, true)));
            }
            NodeKind::Element => {
                let name = write_start_tag(&node, outermost, out);
                let children: Vec<Node> = node.children().collect();
                if children.is_empty() {
                    out.push_str("/>");
                } else {
                    out.push('>');
                    stack.push(Step::Close(name));
                    stack.extend(children.into_iter().rev().map(|c| Step::Visit(c, false)));
                }
            }
            NodeKind::Text => escape_text(&node.string_value(), out),
            NodeKind::Comment => {
                out.push_str("<!--");
                out.push_str(&node.string_value());
                out.push_str("-->");
            }
            NodeKind::ProcessingInstruction => {
                out.push_str("<?");
                out.push_str(node.name().map(|n| n.local_name()).unwrap_or(""));
                let data = node.string_value();
                if !data.is_empty() {
                    out.push(' ');
                    out.push_str(&data);
                }
                out.push_str("?>");
            }
            NodeKind::Attribute | NodeKind::Namespace => {}
        }
    }
}

/// Writes `<name` with namespace declarations and attributes (without the
/// closing `>`), returning the element name.
fn write_start_tag(node: &Node, outermost: bool, out: &mut String) -> String {
    let name = node.name().map(|n| n.lexical()).unwrap_or_default();
    out.push('<');
    out.push_str(&name);
    let declarations: Vec<(Option<String>, String)> = if outermost {
        node.in_scope_namespaces().into_iter().filter(|(p, _)| p.as_deref() != Some("xml")).collect()
    } else {
        // XML 1.0 has no undeclarations of prefixes.
        let declarations = node.namespace_declarations().into_iter().filter(|(p, u)| p.is_none() || !u.is_empty());
        declarations.map(|(p, u)| (p.map(str::to_owned), u.to_owned())).collect()
    };
    for (prefix, uri) in declarations {
        match prefix {
            Some(p) => {
                out.push_str(" xmlns:");
                out.push_str(&p);
            }
            None => out.push_str(" xmlns"),
        }
        out.push_str("=\"");
        escape_attribute(&uri, out);
        out.push('"');
    }
    for attribute in node.attributes() {
        out.push(' ');
        out.push_str(&attribute.name().map(|n| n.lexical()).unwrap_or_default());
        out.push_str("=\"");
        escape_attribute(&attribute.string_value(), out);
        out.push('"');
    }
    name
}

fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            c if !is_xml_char(c) => out.push_str(&format!("&#x{:X};", u32::from(c))),
            c => out.push(c),
        }
    }
}

fn escape_attribute(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c if !is_xml_char(c) => out.push_str(&format!("&#x{:X};", u32::from(c))),
            c => out.push(c),
        }
    }
}

/// Serializes an item with the adaptive output method (XSLT and XQuery
/// Serialization 3.1 §10): nodes as XML, strings quoted, other atomic values
/// as literals or constructor calls, maps as `map{k:v,...}`, arrays as
/// `[a,b]`, and function items as `name#arity`. Nested maps and arrays are
/// written with an explicit work list, so any depth is safe.
pub fn serialize_adaptive(item: &nimloth_xdm::Item) -> String {
    let mut out = String::new();
    // Without limits there is nothing that can fail.
    let _ = adaptive(item, &mut out, None, usize::MAX, &WorkBudget::unlimited());
    out
}

/// Appends the adaptive form of `item`, with the parameters for nodes and for what other
/// output methods write in it (§10.1); `err:XPDY0130` when the output
/// exceeds `max_length` bytes.
pub(crate) fn adaptive(
    item: &nimloth_xdm::Item,
    out: &mut String,
    params: Option<&OutputParams>,
    max_length: usize,
    budget: &WorkBudget,
) -> Result<()> {
    let mut pending: Vec<Task<'_>> = vec![Task::Item(item)];
    while let Some(task) = pending.pop() {
        budget.spend(1)?;
        if out.len() > max_length {
            return Err(Error::dynamic_limit(format!("serialized output exceeds the limit of {max_length} bytes")));
        }
        match task {
            Task::Item(nimloth_xdm::Item::Node(node)) if params.is_some() => {
                if let Some(params) = params {
                    out.push_str(&node_markup(node, params, budget)?);
                }
            }
            // Nodes are written as XML 1.0.
            Task::Item(nimloth_xdm::Item::Node(node)) => {
                let text = serialize_node(node);
                if has_unusual_references(&text) && has_illegal_characters(node) {
                    return Err(Error::new("SERE0006", "a node has characters that XML 1.0 does not allow"));
                }
                out.push_str(&text);
            }
            Task::Text(t) => out.push_str(t),
            Task::Owned(t) => out.push_str(&t),
            Task::Item(item) => {
                match item {
                    nimloth_xdm::Item::Atomic(value) => budget.spend(digits_cost(value))?,
                    nimloth_xdm::Item::Map(map) => {
                        map.entries().try_for_each(|(key, _)| budget.spend(digits_cost(key)))?;
                    }
                    _ => {}
                }
                write_adaptive(item, params, out, &mut pending);
            }
            Task::Sequence(seq) => {
                if seq.len() == 1 {
                    if let Some(item) = seq.first() {
                        pending.push(Task::Item(item));
                    }
                } else {
                    pending.push(Task::Text(")"));
                    for (i, item) in seq.iter().enumerate().rev() {
                        pending.push(Task::Item(item));
                        if i > 0 {
                            pending.push(Task::Text(","));
                        }
                    }
                    pending.push(Task::Text("("));
                }
            }
        }
    }
    Ok(())
}

/// Whether serialized XML may contain references to other characters than tabs
/// and line ends.
fn has_unusual_references(text: &str) -> bool {
    text.split("&#x").skip(1).any(|rest| !["9;", "A;", "D;"].iter().any(|known| rest.starts_with(known)))
}

fn has_illegal_characters(node: &Node) -> bool {
    let illegal = |n: &Node| n.string_value().contains(|c| !is_xml_char(c));
    illegal(node) || node.axis(Axis::DescendantOrSelf).any(|n| n.attributes().any(|a| illegal(&a)))
}

/// Pending output of the adaptive serializer (processed last-in first-out).
enum Task<'a> {
    Text(&'static str),
    Owned(String),
    Item(&'a nimloth_xdm::Item),
    Sequence(&'a nimloth_xdm::Sequence),
}

fn write_adaptive_atomic(a: &nimloth_xdm::AtomicValue, params: Option<&OutputParams>, out: &mut String) {
    use nimloth_xdm::{AtomicType, AtomicValue};
    // Strings and constructors go through the text output method.
    let text = |s: &str, out: &mut String| match params {
        Some(params) => params.plain_text(s, out),
        None => out.push_str(s),
    };
    match a.plain() {
        AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => {
            text(&format!("\"{}\"", s.replace('"', "\"\"")), out);
        }
        AtomicValue::Boolean(b) => out.push_str(if *b { "true()" } else { "false()" }),
        AtomicValue::Integer(..) | AtomicValue::Decimal(_) => out.push_str(&a.string_value()),
        AtomicValue::Double(d) if d.is_finite() => {
            // As fn:format-number with the picture "0.0##…e0".
            let s = format!("{d:e}");
            match s.split_once('e') {
                Some((digits, exponent)) if !digits.contains('.') => {
                    out.push_str(&format!("{digits}.0e{exponent}"));
                }
                _ => out.push_str(&s),
            }
        }
        AtomicValue::Double(_) => out.push_str(&a.string_value()),
        AtomicValue::QName(q) => {
            out.push_str("Q{");
            out.push_str(q.namespace().unwrap_or(""));
            out.push('}');
            out.push_str(q.local_name());
        }
        other => {
            let t: AtomicType = other.atomic_type().primitive();
            text(&format!("xs:{}(\"{}\")", t.local_name(), other.string_value()), out);
        }
    }
}

fn write_adaptive<'a>(
    item: &'a nimloth_xdm::Item,
    params: Option<&OutputParams>,
    out: &mut String,
    pending: &mut Vec<Task<'a>>,
) {
    use nimloth_xdm::Item;
    match item {
        Item::Atomic(a) => write_adaptive_atomic(a, params, out),
        Item::Node(n) => out.push_str(&serialize_node(n)),
        Item::Map(m) => {
            out.push_str("map{");
            pending.push(Task::Text("}"));
            let entries: Vec<_> = m.entries().collect();
            for (i, (k, v)) in entries.into_iter().enumerate().rev() {
                pending.push(Task::Sequence(v));
                let mut key = String::new();
                if i > 0 {
                    key.push(',');
                }
                write_adaptive_atomic(k, params, &mut key);
                key.push(':');
                pending.push(Task::Owned(key));
            }
        }
        Item::Array(a) => {
            out.push('[');
            pending.push(Task::Text("]"));
            for (i, member) in a.members().iter().enumerate().rev() {
                pending.push(Task::Sequence(member));
                if i > 0 {
                    pending.push(Task::Text(","));
                }
            }
        }
        Item::Function(f) => match f.name() {
            Some(name) => {
                // The conventional prefixes of §10.
                let prefix = match name.namespace() {
                    Some(namespaces::FN) => Some("fn"),
                    Some(namespaces::MATH) => Some("math"),
                    Some(namespaces::MAP) => Some("map"),
                    Some(namespaces::ARRAY) => Some("array"),
                    Some(namespaces::XS) => Some("xs"),
                    _ => None,
                };
                match prefix {
                    Some(prefix) => out.push_str(&format!("{prefix}:{}#{}", name.local_name(), f.arity())),
                    None => out.push_str(&format!("{}#{}", name.eqname(), f.arity())),
                }
            }
            None => out.push_str(&format!("(anonymous-function)#{}", f.arity())),
        },
    }
}
