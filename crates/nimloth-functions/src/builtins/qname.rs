//! Functions related to QNames (F&O 3.1 §10).

use nimloth_xdm::chars::{is_ncname, is_qname, trim_xml_whitespace};
use nimloth_xdm::{AtomicType, AtomicValue, Error, Item, QName, Result, Sequence};

use super::Registrar;
use super::util::{opt_atomic, opt_node, opt_string, string_arg};
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("QName", &["xs:string?", "xs:string"], "xs:QName", fn_qname);
    r.add("resolve-QName", &["xs:string?", "element()"], "xs:QName?", fn_resolve_qname);
    r.add("local-name-from-QName", &["xs:QName?"], "xs:NCName?", |_, a| {
        Ok(with_qname(&a[0], |q| AtomicValue::String(q.local_name().into(), AtomicType::NcName)))
    });
    r.add("namespace-uri-from-QName", &["xs:QName?"], "xs:anyURI?", |_, a| {
        Ok(with_qname(&a[0], |q| AtomicValue::AnyUri(q.namespace().unwrap_or("").into())))
    });
    r.add("prefix-from-QName", &["xs:QName?"], "xs:NCName?", |_, a| match opt_atomic(&a[0]) {
        Some(AtomicValue::QName(q)) => Ok(q
            .prefix()
            .map(|p| Sequence::from(AtomicValue::String(p.into(), AtomicType::NcName)))
            .unwrap_or_default()),
        _ => Ok(Sequence::empty()),
    });
    r.add_context("namespace-uri-for-prefix", &["xs:string?", "element()"], "xs:anyURI?", |ctx, a| {
        let prefix = opt_string(&a[0]).filter(|p| !p.is_empty());
        let Some(element) = opt_node(&a[1]) else {
            return Ok(Sequence::empty());
        };
        let uri = element.lookup_namespace_within(prefix.as_deref(), ctx.budget())?;
        Ok(uri.map(|u| Sequence::from(AtomicValue::AnyUri(u.into()))).unwrap_or_default())
    });
    r.add("in-scope-prefixes", &["element()"], "xs:string*", |_, a| {
        let Some(element) = opt_node(&a[0]) else {
            return Ok(Sequence::empty());
        };
        Ok(element
            .in_scope_namespaces()
            .into_iter()
            .map(|(p, _)| Item::Atomic(AtomicValue::string(p.unwrap_or_default())))
            .collect())
    });
}

fn with_qname(arg: &Sequence, f: impl Fn(&QName) -> AtomicValue) -> Sequence {
    match opt_atomic(arg) {
        Some(AtomicValue::QName(q)) => Sequence::from(f(q)),
        _ => Sequence::empty(),
    }
}

fn fn_qname(_: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
    let uri = string_arg(&args[0]);
    let lexical = string_arg(&args[1]);
    if !is_qname(&lexical) {
        return Err(Error::new("FOCA0002", format!("'{lexical}' is not a valid lexical QName")));
    }
    let q = match lexical.split_once(':') {
        Some((prefix, local)) => {
            if uri.is_empty() {
                return Err(Error::new("FOCA0002", "a prefixed QName requires a namespace URI"));
            }
            QName::with_prefix(Some(prefix), Some(&uri), local)
        }
        None => QName::new(Some(&uri), &lexical),
    };
    Ok(Sequence::from(AtomicValue::QName(q)))
}

fn fn_resolve_qname(ctx: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
    let Some(lexical) = opt_string(&args[0]) else {
        return Ok(Sequence::empty());
    };
    let lexical = trim_xml_whitespace(&lexical).to_owned();
    if !is_qname(&lexical) {
        return Err(Error::new("FOCA0002", format!("'{lexical}' is not a valid lexical QName")));
    }
    let Some(element) = opt_node(&args[1]) else {
        return Ok(Sequence::empty());
    };
    let (prefix, local) = match lexical.split_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, lexical.as_str()),
    };
    debug_assert!(is_ncname(local));
    let uri = element.lookup_namespace_within(prefix, ctx.budget())?;
    if prefix.is_some() && uri.is_none() {
        return Err(Error::new("FONS0004", format!("no namespace binding for prefix in '{lexical}'")));
    }
    Ok(Sequence::from(AtomicValue::QName(QName::with_prefix(prefix, uri.as_deref(), local))))
}
