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
    r.add_focus("data", &[], "xs:anyAtomicType*", |ctx, _| atomized(&Sequence::one(context_item(ctx)?)));
    r.add("data", &["item()*"], "xs:anyAtomicType*", |_, args| atomized(&args[0]));
    r.add_focus("node-name", &[], "xs:QName?", |ctx, _| Ok(node_name(Some(&context_node(ctx)?))));
    r.add("node-name", &["node()?"], "xs:QName?", |_, args| Ok(node_name(opt_node(&args[0]))));
    r.add_focus("base-uri", &[], "xs:anyURI?", |ctx, _| Ok(base_uri(Some(&context_node(ctx)?))));
    r.add("base-uri", &["node()?"], "xs:anyURI?", |_, args| Ok(base_uri(opt_node(&args[0]))));
    r.add_focus("document-uri", &[], "xs:anyURI?", |ctx, _| Ok(document_uri(Some(&context_node(ctx)?))));
    r.add("document-uri", &["node()?"], "xs:anyURI?", |_, args| Ok(document_uri(opt_node(&args[0]))));
}

fn string_of(item: &Item) -> Result<Sequence> {
    Ok(Sequence::from(AtomicValue::string(item.string_value()?)))
}

fn node_name(node: Option<&pegnix_xdm::Node>) -> Sequence {
    match node.and_then(|n| n.name()) {
        Some(q) => Sequence::from(AtomicValue::QName(q.clone())),
        None => Sequence::empty(),
    }
}

fn base_uri(node: Option<&pegnix_xdm::Node>) -> Sequence {
    match node.and_then(|n| n.base_uri()) {
        Some(u) => Sequence::from(AtomicValue::AnyUri(u.as_str().into())),
        None => Sequence::empty(),
    }
}

fn document_uri(node: Option<&pegnix_xdm::Node>) -> Sequence {
    match node.and_then(|n| n.document_uri()) {
        Some(u) => Sequence::from(AtomicValue::AnyUri(u.into())),
        None => Sequence::empty(),
    }
}

/// `fn:resolve-uri` (F&O 3.1 §6.1).
pub(super) fn register_resolve_uri(r: &mut Registrar<'_>) {
    r.add("resolve-uri", &["xs:string?"], "xs:anyURI?", |ctx, a| {
        let base = ctx.static_base_uri().map(str::to_owned);
        resolve_uri(&a[0], base)
    });
    r.add("resolve-uri", &["xs:string?", "xs:string"], "xs:anyURI?", |_, a| {
        resolve_uri(&a[0], Some(super::util::string_arg(&a[1])))
    });
}

fn resolve_uri(relative: &Sequence, base: Option<String>) -> pegnix_xdm::Result<Sequence> {
    let Some(relative) = super::util::opt_string(relative) else {
        return Ok(Sequence::empty());
    };
    if !pegnix_xdm::uri::is_valid_reference(&relative) {
        return Err(pegnix_xdm::Error::new("FORG0002", format!("'{relative}' is not a valid URI reference")));
    }
    if pegnix_xdm::uri::is_absolute(&relative) {
        return Ok(Sequence::from(AtomicValue::AnyUri(relative.into())));
    }
    let base = base.ok_or_else(|| pegnix_xdm::Error::new("FONS0005", "the static base URI is absent"))?;
    if base.contains('#') || !pegnix_xdm::uri::is_absolute(&base) || !pegnix_xdm::uri::is_valid_reference(&base) {
        return Err(pegnix_xdm::Error::new("FORG0002", format!("'{base}' is not a valid absolute base URI")));
    }
    let resolved = pegnix_xdm::uri::resolve(&base, &relative)
        .ok_or_else(|| pegnix_xdm::Error::new("FORG0002", "cannot resolve the URI"))?;
    Ok(Sequence::from(AtomicValue::AnyUri(resolved.into())))
}

/// `fn:data`: the atomized items (arrays flattened; FOTY0013 for functions).
fn atomized(seq: &Sequence) -> pegnix_xdm::Result<Sequence> {
    Ok(seq.atomize()?.into_iter().map(Item::Atomic).collect())
}
