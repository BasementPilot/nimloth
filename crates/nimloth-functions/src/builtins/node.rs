//! Functions on nodes (F&O 3.1 §13).

use nimloth_xdm::node::Axis;
use nimloth_xdm::{AtomicValue, Item, Node, NodeKind, Result, Sequence, WorkBudget, namespaces};

use super::Registrar;
use super::util::{context_node, opt_node, string_arg};

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add_focus("name", &[], "xs:string", |ctx, _| Ok(name(Some(&context_node(ctx)?))));
    r.add("name", &["node()?"], "xs:string", |_, a| Ok(name(opt_node(&a[0]))));
    r.add_focus("local-name", &[], "xs:string", |ctx, _| Ok(local_name(Some(&context_node(ctx)?))));
    r.add("local-name", &["node()?"], "xs:string", |_, a| Ok(local_name(opt_node(&a[0]))));
    r.add_focus("namespace-uri", &[], "xs:anyURI", |ctx, _| Ok(namespace_uri(Some(&context_node(ctx)?))));
    r.add("namespace-uri", &["node()?"], "xs:anyURI", |_, a| Ok(namespace_uri(opt_node(&a[0]))));
    r.add_focus("root", &[], "node()", |ctx, _| Ok(Sequence::from(context_node(ctx)?.root())));
    r.add("root", &["node()?"], "node()?", |_, a| {
        Ok(opt_node(&a[0]).map(|n| Sequence::from(n.root())).unwrap_or_default())
    });
    r.add_focus("has-children", &[], "xs:boolean", |ctx, _| Ok(Sequence::from(context_node(ctx)?.has_children())));
    r.add("has-children", &["node()?"], "xs:boolean", |_, a| {
        Ok(Sequence::from(opt_node(&a[0]).is_some_and(Node::has_children)))
    });
    r.add("innermost", &["node()*"], "node()*", |_, a| Ok(innermost(&a[0])));
    r.add("outermost", &["node()*"], "node()*", |_, a| Ok(outermost(&a[0])));
    r.add_focus("lang", &["xs:string?"], "xs:boolean", |ctx, a| {
        Ok(Sequence::from(lang(&string_arg(&a[0]), &context_node(ctx)?, ctx.budget())?))
    });
    r.add("lang", &["xs:string?", "node()"], "xs:boolean", |ctx, a| {
        let Some(node) = opt_node(&a[1]) else { return Ok(Sequence::from(false)) };
        Ok(Sequence::from(lang(&string_arg(&a[0]), node, ctx.budget())?))
    });
}

fn name(node: Option<&Node>) -> Sequence {
    let s = node.and_then(Node::name).map(|q| q.lexical()).unwrap_or_default();
    Sequence::from(AtomicValue::string(s))
}

fn local_name(node: Option<&Node>) -> Sequence {
    let s = node.and_then(Node::name).map(|q| q.local_name().to_owned()).unwrap_or_default();
    Sequence::from(AtomicValue::string(s))
}

fn namespace_uri(node: Option<&Node>) -> Sequence {
    let s = node.and_then(Node::name).and_then(|q| q.namespace()).unwrap_or("");
    Sequence::from(AtomicValue::AnyUri(s.into()))
}

fn sorted_nodes(seq: &Sequence) -> Vec<Node> {
    let mut nodes: Vec<Node> = seq.iter().filter_map(|i| i.as_node().cloned()).collect();
    nodes.sort();
    nodes.dedup();
    nodes
}

/// Nodes of the input that are not ancestors of other nodes in the input.
/// In document order a node's descendants follow it immediately, so it
/// suffices to look at the next node (linear time after sorting).
fn innermost(seq: &Sequence) -> Sequence {
    let nodes = sorted_nodes(seq);
    nodes
        .iter()
        .enumerate()
        .filter(|(i, n)| nodes.get(i + 1).is_none_or(|next| !n.is_ancestor_of(next)))
        .map(|(_, n)| Item::Node(n.clone()))
        .collect()
}

/// Nodes of the input that have no ancestor in the input: in document order,
/// a node is covered iff the last kept node is its ancestor.
fn outermost(seq: &Sequence) -> Sequence {
    let mut kept: Vec<Node> = Vec::new();
    for n in sorted_nodes(seq) {
        if !kept.last().is_some_and(|k| k.is_ancestor_of(&n)) {
            kept.push(n);
        }
    }
    kept.into_iter().map(Item::Node).collect()
}

/// `fn:lang`: compares the nearest `xml:lang` value case-insensitively,
/// also accepting it when it starts with `$testlang` followed by `-`.
fn lang(test: &str, node: &Node, budget: &WorkBudget) -> Result<bool> {
    let mut visited = 0_usize;
    let value = node.axis(Axis::AncestorOrSelf).inspect(|_| visited += 1).find_map(|n| {
        if n.kind() == NodeKind::Element {
            n.attribute(Some(namespaces::XML), "lang").map(|a| a.string_value())
        } else {
            None
        }
    });
    budget.spend_items(visited / 32)?;
    Ok(match value {
        None => false,
        Some(v) => {
            let v = v.to_ascii_lowercase();
            let t = test.to_ascii_lowercase();
            v == t || v.strip_prefix(&t).is_some_and(|rest| rest.starts_with('-'))
        }
    })
}
