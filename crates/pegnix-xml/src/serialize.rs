//! A minimal XML serializer for nodes (XSLT and XQuery Serialization 3.1,
//! XML output method, without indentation or character maps).

use pegnix_xdm::{Node, NodeKind};

/// Serializes a node (and its subtree) as XML.
///
/// Namespace declarations in scope at the node are written on the
/// outermost element so that the output is namespace-well-formed.
/// Attribute and namespace nodes are rendered as `name="value"`.
pub fn serialize_node(node: &Node) -> String {
    let mut out = String::new();
    match node.kind() {
        NodeKind::Attribute => {
            let name = node.name().map(|n| n.lexical()).unwrap_or_default();
            out.push_str(&name);
            out.push_str("=\"");
            escape_attribute(&node.string_value(), &mut out);
            out.push('"');
        }
        NodeKind::Namespace => out.push_str(&node.string_value()),
        _ => write_node(node, true, &mut out),
    }
    out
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
        node.namespace_declarations().into_iter().map(|(p, u)| (p.map(str::to_owned), u.to_owned())).collect()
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
            c => out.push(c),
        }
    }
}
