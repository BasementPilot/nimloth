//! Comparing trees as if by their canonical form.

use nimloth::{Axis, Document, Node, NodeKind, ParseOptions};

use crate::catalog::namespaces;

/// How trees are compared.
#[derive(Clone, Copy)]
pub struct Comparison {
    /// Prefixes and namespace declarations do not matter.
    pub ignore_prefixes: bool,
}

fn name(node: &Node, comparison: Comparison) -> String {
    let Some(name) = node.name() else { return String::new() };
    match name.namespace() {
        Some(uri) if comparison.ignore_prefixes => format!("{{{uri}}}{}", name.local_name()),
        Some(uri) => format!("{{{uri}}}{}", name.lexical()),
        None => name.local_name().to_owned(),
    }
}

fn scope(node: &Node) -> Vec<(String, String)> {
    let mut all = namespaces(node);
    all.retain(|(prefix, uri)| prefix != "xml" && !uri.is_empty());
    all.sort();
    all
}

/// Appends nodes in a form where equal trees give equal texts. Whitespace
/// at the top does not matter.
pub fn write(nodes: &[Node], comparison: Comparison) -> String {
    enum Step {
        Start(Node, bool),
        End(String),
    }
    let mut out = String::new();
    let mut steps: Vec<Step> = nodes.iter().rev().map(|n| Step::Start(n.clone(), true)).collect();
    while let Some(step) = steps.pop() {
        let (node, top) = match step {
            Step::End(name) => {
                out.push_str(&format!("</{name}>"));
                continue;
            }
            Step::Start(node, top) => (node, top),
        };
        match node.kind() {
            NodeKind::Document => {
                let children: Vec<Node> = node.children().collect();
                steps.extend(children.into_iter().rev().map(|c| Step::Start(c, true)));
            }
            NodeKind::Text => {
                let text = node.string_value();
                if !top || !text.trim().is_empty() {
                    out.push_str(&text.replace('&', "&amp;").replace('<', "&lt;").replace('\r', "&#xD;"));
                }
            }
            NodeKind::Comment => out.push_str(&format!("<!--{}-->", node.string_value())),
            NodeKind::ProcessingInstruction => {
                out.push_str(&format!("<?{} {}?>", name(&node, comparison), node.string_value()));
            }
            NodeKind::Element => {
                let tag = name(&node, comparison);
                out.push_str(&format!("<{tag}"));
                if !comparison.ignore_prefixes {
                    let outer = node.parent().filter(|p| p.kind() == NodeKind::Element && !top);
                    let own = scope(&node);
                    if outer.map(|p| scope(&p)) != Some(own.clone()) {
                        for (prefix, uri) in own {
                            out.push_str(&format!(" xmlns:{prefix}='{uri}'"));
                        }
                    }
                }
                let mut attributes: Vec<(String, String)> =
                    node.attributes().map(|a| (name(&a, comparison), a.string_value())).collect();
                attributes.sort();
                for (name, value) in attributes {
                    out.push_str(&format!(" {name}={value:?}"));
                }
                out.push('>');
                steps.push(Step::End(tag));
                let children: Vec<Node> = node.children().collect();
                steps.extend(children.into_iter().rev().map(|c| Step::Start(c, false)));
            }
            NodeKind::Attribute | NodeKind::Namespace => {
                out.push_str(&format!("{}={:?}", name(&node, comparison), node.string_value()));
            }
        }
    }
    out
}

/// Parses a document or a fragment; its nodes.
pub fn fragment(text: &str, xml_version: Option<&str>) -> Option<Vec<Node>> {
    let text = text.trim_start_matches('\u{FEFF}');
    let options = ParseOptions { resolver: crate::catalog::resolver(), ..ParseOptions::default() };
    if let Ok(document) = Document::parse_with(text.trim_start(), &options) {
        return Some(document.root().children().collect());
    }
    let body = match text.trim_start().strip_prefix("<?xml ") {
        Some(rest) => rest.split_once("?>").map(|(_, body)| body)?,
        None => text,
    };
    let declaration = if xml_version == Some("1.1") { "<?xml version='1.1'?>" } else { "" };
    let document = Document::parse_with(&format!("{declaration}<wrapper>{body}</wrapper>"), &options).ok()?;
    let wrapper = document.root().children().next()?;
    Some(wrapper.axis(Axis::Child).collect())
}
