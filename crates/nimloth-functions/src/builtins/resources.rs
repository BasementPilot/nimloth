//! Functions that access external resources (F&O 3.1 §14.6, §14.8):
//! `fn:doc`, `fn:doc-available`, `fn:collection`, `fn:uri-collection`,
//! `fn:unparsed-text` and friends, `fn:json-doc`, `fn:parse-xml`,
//! `fn:parse-xml-fragment` and the environment variable functions.

use nimloth_xdm::{AtomicValue, DocumentBuilder, Error, ErrorCategory, Item, Node, NodeKind, Result, Sequence, uri};
use nimloth_xml::ParseOptions;
use std::borrow::Cow;

use super::Registrar;
use super::util::{opt_string, string_arg};
use crate::context::FunctionContext;
use crate::resources::{decode_any, decode_text};

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add_context("doc", &["xs:string?"], "document-node()?", |ctx, a| match opt_string(&a[0]) {
        Some(u) => Ok(Sequence::from(Item::Node(doc(ctx, &u)?))),
        None => Ok(Sequence::empty()),
    });
    r.add_context("doc-available", &["xs:string?"], "xs:boolean", |ctx, a| {
        Ok(Sequence::from(opt_string(&a[0]).is_some_and(|u| doc(ctx, &u).is_ok())))
    });
    r.add_context("unparsed-text", &["xs:string?"], "xs:string?", fn_unparsed_text);
    r.add_context("unparsed-text", &["xs:string?", "xs:string"], "xs:string?", fn_unparsed_text);
    r.add_context("unparsed-text-lines", &["xs:string?"], "xs:string*", fn_unparsed_text_lines);
    r.add_context("unparsed-text-lines", &["xs:string?", "xs:string"], "xs:string*", fn_unparsed_text_lines);
    r.add_context("unparsed-text-available", &["xs:string?"], "xs:boolean", fn_unparsed_text_available);
    r.add_context("unparsed-text-available", &["xs:string?", "xs:string"], "xs:boolean", fn_unparsed_text_available);
    r.add_context("collection", &[], "item()*", |ctx, _| collection(ctx, None));
    r.add_context("collection", &["xs:string?"], "item()*", |ctx, a| {
        collection(ctx, opt_string(&a[0]).map(Cow::into_owned))
    });
    r.add_context("uri-collection", &[], "xs:anyURI*", |ctx, _| uri_collection(ctx, None));
    r.add_context("uri-collection", &["xs:string?"], "xs:anyURI*", |ctx, a| {
        uri_collection(ctx, opt_string(&a[0]).map(Cow::into_owned))
    });
    r.add_context("json-doc", &["xs:string?"], "item()?", fn_json_doc);
    r.add_context("json-doc", &["xs:string?", "map(*)"], "item()?", fn_json_doc);
    r.add_context("parse-xml", &["xs:string?"], "document-node()?", fn_parse_xml);
    r.add_context("parse-xml-fragment", &["xs:string?"], "document-node()?", fn_parse_xml_fragment);
    r.add_context("environment-variable", &["xs:string"], "xs:string?", |ctx, a| {
        let name = string_arg(&a[0]);
        let value =
            ctx.resources().and_then(|r| r.environment().iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone()));
        Ok(value.map(|v| Sequence::from(v.as_str())).unwrap_or_default())
    });
    r.add_context("available-environment-variables", &[], "xs:string*", |ctx, _| {
        let names: Vec<Item> = ctx
            .resources()
            .map(|r| r.environment().iter().map(|(n, _)| Item::Atomic(AtomicValue::string(n.as_str()))).collect())
            .unwrap_or_default();
        Ok(Sequence::from_vec(names))
    });
}

/// Resolves a URI reference against the static base URI; `code` is the
/// error raised for invalid references, `unresolved` the one for relative
/// references without a base URI.
fn resolve(ctx: &dyn FunctionContext, reference: &str, code: &str, unresolved: &str) -> Result<String> {
    let reference = reference.trim();
    if !uri::is_valid_reference(reference) {
        return Err(Error::new(code, format!("invalid URI '{reference}'")));
    }
    if uri::is_absolute(reference) {
        return Ok(reference.to_owned());
    }
    ctx.static_base_uri().and_then(|base| uri::resolve(base, reference)).ok_or_else(|| {
        Error::new(unresolved, format!("cannot resolve the relative URI '{reference}' without a base URI"))
    })
}

fn doc(ctx: &mut dyn FunctionContext, reference: &str) -> Result<Node> {
    let absolute = resolve(ctx, reference, "FODC0005", "FODC0002")?;
    if let Some(node) = ctx.cached_document(&absolute) {
        return ctx.prepare_document(node);
    }
    let not_found = || Error::new("FODC0002", format!("cannot retrieve the document '{absolute}'"));
    let resources = ctx.resources().ok_or_else(not_found)?;
    let node = if let Some(d) = resources.document(&absolute) {
        d
    } else {
        let bytes = resources.bytes(&absolute).ok_or_else(not_found)?.map_err(|e| Error::new("FODC0002", e))?;
        let options = resources.source_options().document_uri(absolute.clone());
        let document = nimloth_xml::parse_document_within(&bytes, &options, ctx.budget()).map_err(|e| {
            if must_pass(&e) {
                e
            } else {
                Error::new("FODC0002", format!("cannot parse '{absolute}': {}", e.message()))
            }
        })?;
        document.root()
    };
    ctx.cache_document(&absolute, node.clone());
    ctx.prepare_document(node)
}

/// The decoded text of a resource (F&O 3.1 §14.8.1).
fn text_resource(ctx: &dyn FunctionContext, href: &str, encoding: Option<&str>) -> Result<String> {
    decode_text(&text_bytes(ctx, href)?, encoding, ctx.xml_version())
}

fn text_bytes(ctx: &dyn FunctionContext, href: &str) -> Result<Vec<u8>> {
    if href.contains('#') {
        return Err(Error::new("FOUT1170", format!("'{href}' contains a fragment identifier")));
    }
    let absolute = resolve(ctx, href, "FOUT1170", "FOUT1170")?;
    let not_found = || Error::new("FOUT1170", format!("cannot retrieve '{absolute}'"));
    let bytes = ctx
        .resources()
        .and_then(|r| r.bytes(&absolute))
        .ok_or_else(not_found)?
        .map_err(|e| Error::new("FOUT1170", e))?;
    ctx.budget().spend_text(bytes.len())?;
    Ok(bytes)
}

fn fn_unparsed_text(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let Some(href) = opt_string(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let encoding = a.get(1).map(string_arg);
    let text = text_resource(ctx, &href, encoding.as_deref())?;
    ctx.limits().check_string_length(text.len())?;
    Ok(Sequence::from(text.as_str()))
}

/// Splits text into lines at CR LF, CR or LF; a final line terminator does
/// not start another line.
fn lines(text: &str) -> Vec<String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = normalized.strip_suffix('\n').unwrap_or(&normalized);
    if normalized.is_empty() {
        return Vec::new();
    }
    body.split('\n').map(str::to_owned).collect()
}

fn fn_unparsed_text_lines(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let Some(href) = opt_string(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let encoding = a.get(1).map(string_arg);
    let text = text_resource(ctx, &href, encoding.as_deref())?;
    ctx.limits().check_string_length(text.len())?;
    let lines = lines(&text);
    ctx.limits().check_sequence_length(lines.len())?;
    Ok(lines.into_iter().map(|l| Item::Atomic(AtomicValue::string(l.as_str()))).collect())
}

fn fn_unparsed_text_available(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let Some(href) = opt_string(&a[0]) else {
        return Ok(Sequence::from(false));
    };
    let encoding = a.get(1).map(string_arg);
    Ok(Sequence::from(text_resource(ctx, &href, encoding.as_deref()).is_ok()))
}

/// A document of a collection, which is the same at every call.
fn prepare_member(ctx: &mut dyn FunctionContext, node: Node) -> Result<Node> {
    let Some(uri) = node.document_uri().map(str::to_owned) else {
        return ctx.prepare_document(node);
    };
    if let Some(known) = ctx.cached_document(&uri) {
        return ctx.prepare_document(known);
    }
    ctx.cache_document(&uri, node.clone());
    ctx.prepare_document(node)
}

fn collection(ctx: &mut dyn FunctionContext, reference: Option<String>) -> Result<Sequence> {
    let key = match &reference {
        Some(r) => Some(resolve(ctx, r, "FODC0004", "FODC0002")?),
        None => None,
    };
    let items = ctx.resources().and_then(|r| r.collection(key.as_deref(), ctx.budget()));
    match items {
        Some(items) => {
            let mut out = Vec::new();
            for item in items? {
                out.push(match item {
                    Item::Node(n) => Item::Node(prepare_member(ctx, n)?),
                    other => other,
                });
            }
            Ok(Sequence::from_vec(out))
        }
        None => Err(Error::new(
            "FODC0002",
            match key {
                Some(k) => format!("unknown collection '{k}'"),
                None => "no default collection is defined".to_owned(),
            },
        )),
    }
}

fn uri_collection(ctx: &mut dyn FunctionContext, reference: Option<String>) -> Result<Sequence> {
    let key = match &reference {
        Some(r) => Some(resolve(ctx, r, "FODC0004", "FODC0002")?),
        None => None,
    };
    let uris = ctx.resources().and_then(|r| r.uri_collection(key.as_deref()));
    match uris {
        Some(uris) => Ok(uris.into_iter().map(|u| Item::Atomic(AtomicValue::AnyUri(u.as_str().into()))).collect()),
        None => Err(Error::new("FODC0002", "unknown URI collection")),
    }
}

fn fn_json_doc(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let Some(href) = opt_string(&a[0]) else {
        return Ok(Sequence::empty());
    };
    // The parser decides about characters that XML does not have.
    let text = decode_any(&text_bytes(ctx, &href)?, None)?;
    let mut args = vec![Sequence::from(text.as_str())];
    if let Some(options) = a.get(1) {
        args.push(options.clone());
    }
    super::json::parse_json(ctx, &args)
}

/// Whether an error reports an unsupported feature (such as external
/// entities) or an exceeded limit, which must not be disguised as a parse
/// error.
pub(crate) fn must_pass(e: &Error) -> bool {
    matches!(e.category(), ErrorCategory::Unsupported | ErrorCategory::Limit)
}

fn parse_error(e: &Error) -> Error {
    if must_pass(e) {
        return e.clone();
    }
    let position = e.location().map(|l| format!(" (XML line {}, column {})", l.line, l.column)).unwrap_or_default();
    Error::new("FODC0006", format!("cannot parse the string as XML: {}{position}", e.message()))
}

fn fn_parse_xml(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let Some(text) = opt_string(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let options = ctx.resources().map(|r| r.parse_options()).unwrap_or_default();
    let options = options.base_uri(ctx.static_base_uri().map(str::to_owned));
    let document = nimloth_xml::parse_str_within(&text, &options, ctx.budget()).map_err(|e| parse_error(&e))?;
    Ok(Sequence::from(Item::Node(document.root())))
}

/// Removes a text declaration (`<?xml version="1.0" encoding="..."?>`)
/// from the start of an external parsed entity.
fn strip_text_declaration(text: &str) -> Result<&str> {
    let Some(rest) = text.strip_prefix("<?xml") else {
        return Ok(text);
    };
    if !rest.starts_with([' ', '\t', '\n', '\r']) {
        return Ok(text);
    }
    let end = rest.find("?>").ok_or_else(|| Error::new("FODC0006", "unterminated text declaration"))?;
    let declaration = &rest[..end];
    // A text declaration has an optional version and a required encoding,
    // and no standalone declaration.
    if !declaration.contains("encoding") || declaration.contains("standalone") {
        return Err(Error::new("FODC0006", "invalid text declaration"));
    }
    Ok(&rest[end + 2..])
}

const WRAPPER: &str = "nimloth-fragment-wrapper";

fn fn_parse_xml_fragment(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let Some(text) = opt_string(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let body = strip_text_declaration(&text)?;
    let wrapped = format!("<{WRAPPER}>{body}</{WRAPPER}>");
    let parsed =
        nimloth_xml::parse_str_within(&wrapped, &ParseOptions::default(), ctx.budget()).map_err(|e| parse_error(&e))?;
    let wrapper = parsed.root().children().next().ok_or_else(|| Error::new("FODC0006", "empty fragment"))?;
    let mut b = DocumentBuilder::new();
    if let Some(base) = ctx.static_base_uri() {
        b.set_base_uri(base);
    }
    copy_children(&wrapper, &mut b)?;
    Ok(Sequence::from(Item::Node(b.finish()?.root())))
}

enum Copy {
    Node(Node),
    End,
}

/// Copies the children of `parent` into `b` (iteratively).
pub(crate) fn copy_children(parent: &Node, b: &mut DocumentBuilder) -> Result<()> {
    let mut stack: Vec<Copy> = parent.children().collect::<Vec<_>>().into_iter().rev().map(Copy::Node).collect();
    while let Some(step) = stack.pop() {
        let node = match step {
            Copy::End => {
                b.end_element()?;
                continue;
            }
            Copy::Node(n) => n,
        };
        match node.kind() {
            NodeKind::Element => {
                let name = node.name().cloned().unwrap_or_else(|| nimloth_xdm::QName::local("x"));
                let declarations = node.namespace_declarations();
                b.start_element(name, &declarations)?;
                for attr in node.attributes() {
                    if let Some(n) = attr.name() {
                        b.attribute(n.clone(), &attr.string_value())?;
                    }
                }
                stack.push(Copy::End);
                stack.extend(node.children().collect::<Vec<_>>().into_iter().rev().map(Copy::Node));
            }
            NodeKind::Text => b.text(&node.string_value()),
            NodeKind::Comment => b.comment(&node.string_value())?,
            NodeKind::ProcessingInstruction => {
                b.processing_instruction(node.name().map(|n| n.local_name()).unwrap_or(""), &node.string_value())?;
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_splitting() {
        assert_eq!(lines("a\r\nb\rc\n"), vec!["a", "b", "c"]);
        assert_eq!(lines("a\n\nb"), vec!["a", "", "b"]);
        assert_eq!(lines("\n"), vec![""]);
        assert!(lines("").is_empty());
    }
}
