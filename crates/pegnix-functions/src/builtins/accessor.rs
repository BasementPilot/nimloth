//! Accessor functions (F&O 3.1 §2).

use pegnix_xdm::{AtomicValue, Item, Result, Sequence};

use super::Registrar;
use super::util::{context_item, context_node, opt_node};

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add_focus("string", &[], "xs:string", |ctx, _| string_of(&context_item(ctx)?));
    r.add("string", &["item()?"], "xs:string", |_, args| match args[0].first() {
        Some(item) => string_of(item),
        None => Ok(Sequence::from(AtomicValue::string(""))),
    });
    r.add_focus("data", &[], "xs:anyAtomicType*", |ctx, _| Ok(Sequence::from(context_item(ctx)?.atomize())));
    r.add("data", &["item()*"], "xs:anyAtomicType*", |_, args| {
        Ok(args[0].iter().map(|i| Item::Atomic(i.atomize())).collect())
    });
    r.add_focus("node-name", &[], "xs:QName?", |ctx, _| Ok(node_name(Some(&context_node(ctx)?))));
    r.add("node-name", &["node()?"], "xs:QName?", |_, args| Ok(node_name(opt_node(&args[0]))));
    r.add_focus("base-uri", &[], "xs:anyURI?", |ctx, _| Ok(base_uri(Some(&context_node(ctx)?))));
    r.add("base-uri", &["node()?"], "xs:anyURI?", |_, args| Ok(base_uri(opt_node(&args[0]))));
    r.add_focus("document-uri", &[], "xs:anyURI?", |ctx, _| Ok(document_uri(Some(&context_node(ctx)?))));
    r.add("document-uri", &["node()?"], "xs:anyURI?", |_, args| Ok(document_uri(opt_node(&args[0]))));
}

fn string_of(item: &Item) -> Result<Sequence> {
    Ok(Sequence::from(AtomicValue::string(item.string_value())))
}

fn node_name(node: Option<&pegnix_xdm::Node>) -> Sequence {
    match node.and_then(|n| n.name()) {
        Some(q) => Sequence::from(AtomicValue::QName(q.clone())),
        None => Sequence::empty(),
    }
}

fn base_uri(node: Option<&pegnix_xdm::Node>) -> Sequence {
    match node.and_then(|n| n.base_uri()) {
        Some(u) => Sequence::from(AtomicValue::AnyUri(u.into())),
        None => Sequence::empty(),
    }
}

fn document_uri(node: Option<&pegnix_xdm::Node>) -> Sequence {
    match node.and_then(|n| n.document_uri()) {
        Some(u) => Sequence::from(AtomicValue::AnyUri(u.into())),
        None => Sequence::empty(),
    }
}
