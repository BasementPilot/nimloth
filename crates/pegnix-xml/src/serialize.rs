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

fn write_node(node: &Node, outermost: bool, out: &mut String) {
    match node.kind() {
        NodeKind::Document => {
            for child in node.children() {
                write_node(&child, true, out);
            }
        }
        NodeKind::Element => write_element(node, outermost, out),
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

fn write_element(node: &Node, outermost: bool, out: &mut String) {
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
    if !node.has_children() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    for child in node.children() {
        write_node(&child, false, out);
    }
    out.push_str("</");
    out.push_str(&name);
    out.push('>');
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
