//! Functions that access external resources (F&O 3.1 §14.6, §14.8):
//! `fn:doc`, `fn:doc-available`, `fn:collection`, `fn:uri-collection`,
//! `fn:unparsed-text` and friends, `fn:json-doc`, `fn:parse-xml`,
//! `fn:parse-xml-fragment` and the environment variable functions.

use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::{
    AtomicValue, DocumentBuilder, Error, ErrorCategory, Item, Location, Node, NodeKind, Result, Sequence, Span, uri,
};
use nimloth_xml::ParseOptions;
use std::borrow::Cow;

use super::Registrar;
use super::util::{opt_string, string_arg};
use crate::context::FunctionContext;
use crate::resources::{check_characters, decode_any, decode_text, unusable_document};

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add_context("doc", &["xs:string?"], "document-node()?", |ctx, a| match opt_string(&a[0]) {
        Some(u) => Ok(Sequence::from(Item::Node(doc(ctx, &u)?))),
        None => Ok(Sequence::empty()),
    });
    r.add_context("doc-available", &["xs:string?"], "xs:boolean", |ctx, a| {
        opt_string(&a[0]).map_or(Ok(Sequence::from(false)), |uri| is_available(doc(ctx, &uri)))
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
    r.add_context("parse-xml", &["xs:string?"], "document-node(element(*))?", fn_parse_xml);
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
    let reference = reference.trim_matches(is_xml_whitespace);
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
    ctx.reads_text(&absolute, false)?;
    let not_found = || Error::new("FODC0002", format!("cannot retrieve the document '{absolute}'"));
    let resources = ctx.resources().ok_or_else(not_found)?;
    let node = if let Some(d) = resources.document(&absolute) {
        d
    } else {
        let bytes = resources
            .bytes_within(&absolute, ctx.budget())?
            .ok_or_else(not_found)?
            .map_err(|e| Error::new("FODC0002", e))?;
        let options = resources.source_options().document_uri(absolute.clone());
        resources.parse(&bytes, &options, ctx.budget()).map_err(|e| unusable_document(&absolute, e))?.root()
    };
    remember(ctx, &absolute, node)
}

/// Keeps a document for later calls. Where evaluations share them, another one can have been faster.
fn remember(ctx: &mut dyn FunctionContext, uri: &str, node: Node) -> Result<Node> {
    ctx.cache_document(uri, node.clone());
    let node = ctx.cached_document(uri).unwrap_or(node);
    ctx.prepare_document(node)
}

/// Whether a resource could be read. An exceeded limit does not mean that there is none.
fn is_available<T>(read: Result<T>) -> Result<Sequence> {
    match read {
        Err(e) if e.category() == ErrorCategory::Limit => Err(e),
        read => Ok(Sequence::from(read.is_ok())),
    }
}

/// The decoded text of a resource (F&O 3.1 §14.8.1).
fn text_resource(ctx: &dyn FunctionContext, href: &str, encoding: Option<&str>) -> Result<String> {
    let text = match text_content(ctx, href)? {
        Text::Decoded(text) => check_characters(&text, ctx.xml_version()).map(|()| text),
        Text::Bytes(bytes) => decode_text(&bytes, encoding, ctx.xml_version()),
    };
    text.map_err(|e| of_resource(&e, href))
}

/// An error in the content of a resource, with the name of it.
fn of_resource(error: &Error, href: &str) -> Error {
    match error.code().local_name() {
        "FOUT1190" | "FOUT1200" | "FOJS0001" | "FOJS0003" => {
            Error::custom(error.code().clone(), format!("'{href}': {}", error.message()))
        }
        _ => error.clone(),
    }
}

/// A text resource as the host has it.
enum Text {
    Decoded(String),
    Bytes(Vec<u8>),
}

fn text_content(ctx: &dyn FunctionContext, href: &str) -> Result<Text> {
    if href.contains('#') {
        return Err(Error::new("FOUT1170", format!("'{href}' contains a fragment identifier")));
    }
    let absolute = resolve(ctx, href, "FOUT1170", "FOUT1170")?;
    ctx.reads_text(&absolute, false)?;
    if let Some(text) = ctx.resources().and_then(|r| r.string(&absolute)) {
        ctx.reads_text(&absolute, true)?;
        ctx.budget().spend_text(text.len())?;
        return Ok(Text::Decoded(text.to_owned()));
    }
    let not_found = || Error::new("FOUT1170", format!("cannot retrieve '{absolute}'"));
    let resources = ctx.resources().ok_or_else(not_found)?;
    let bytes = resources
        .bytes_within(&absolute, ctx.budget())?
        .ok_or_else(not_found)?
        .map_err(|e| Error::new("FOUT1170", e))?;
    ctx.reads_text(&absolute, true)?;
    ctx.budget().spend_text(bytes.len())?;
    Ok(Text::Bytes(bytes))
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
    is_available(text_resource(ctx, &href, encoding.as_deref()))
}

/// A document of a collection, which is the same at every call.
fn prepare_member(ctx: &mut dyn FunctionContext, node: Node) -> Result<Node> {
    let Some(uri) = node.document_uri().map(str::to_owned) else {
        return ctx.prepare_document(node);
    };
    if let Some(known) = ctx.cached_document(&uri) {
        return ctx.prepare_document(known);
    }
    remember(ctx, &uri, node)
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
    let text = match text_content(ctx, &href)? {
        Text::Decoded(text) => text,
        Text::Bytes(bytes) => decode_any(&bytes, None).map_err(|e| of_resource(&e, &href))?,
    };
    let mut args = vec![Sequence::from(text.as_str())];
    if let Some(options) = a.get(1) {
        args.push(options.clone());
    }
    super::json::parse_json(ctx, &args).map_err(|e| of_resource(&e, &href))
}

/// Whether an error reports an unsupported feature (such as external
/// entities) or an exceeded limit, which must not be disguised as a parse
/// error.
pub(crate) fn must_pass(e: &Error) -> bool {
    matches!(e.category(), ErrorCategory::Unsupported | ErrorCategory::Limit)
}

fn parse_error(e: &Error) -> Error {
    match e.category() {
        ErrorCategory::Limit => e.clone(),
        ErrorCategory::Unsupported => Error::unsupported(text_of_not_xml(e.message(), e.location())),
        _ => not_xml(e.message(), e.location()),
    }
}

fn not_xml(message: &str, location: Option<Location>) -> Error {
    Error::new("FODC0006", text_of_not_xml(message, location))
}

/// The place in the string must not be taken for one in the expression.
fn text_of_not_xml(message: &str, location: Option<Location>) -> String {
    let position = location.map(|l| format!(" (XML line {}, column {})", l.line, l.column)).unwrap_or_default();
    format!("cannot parse the string as XML: {message}{position}")
}

fn fn_parse_xml(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let Some(text) = opt_string(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let options = ctx.resources().map(|r| r.parse_options()).unwrap_or_default();
    let options = options.base_uri(ctx.static_base_uri().map(str::to_owned));
    let document = nimloth_xml::parse_str_within(&text, &options, ctx.budget()).map_err(|e| parse_error(&e))?;
    if let Some(resources) = ctx.resources() {
        resources.note_skipped(&document);
    }
    Ok(Sequence::from(Item::Node(document.root())))
}

/// Removes a text declaration (`<?xml version="1.0" encoding="..."?>`)
/// from the start of an external parsed entity, and returns its version.
fn strip_text_declaration(text: &str) -> Result<(&str, Option<&str>)> {
    let Some(rest) = text.strip_prefix("<?xml") else {
        return Ok((text, None));
    };
    if !rest.starts_with([' ', '\t', '\n', '\r']) {
        return Ok((text, None));
    }
    let end = rest.find("?>").ok_or_else(|| Error::new("FODC0006", "unterminated text declaration"))?;
    match text_declaration(&rest[..end]) {
        Some(version) => Ok((&rest[end + 2..], version)),
        None => Err(Error::new("FODC0006", "invalid text declaration")),
    }
}

/// The version, if this is what a text declaration has between `<?xml` and `?>`: an optional version and a
/// required encoding, and no standalone declaration (XML 1.0, productions 77 and 80).
fn text_declaration(text: &str) -> Option<Option<&str>> {
    /// The value of a part, and what is after it.
    fn part<'t>(text: &'t str, name: &str) -> Option<(&'t str, &'t str)> {
        let named = trim_start(text).strip_prefix(name).filter(|_| trim_start(text).len() < text.len())?;
        let value = trim_start(trim_start(named).strip_prefix('=')?);
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        value.get(1..)?.split_once(quote)
    }
    fn trim_start(text: &str) -> &str {
        text.trim_start_matches(is_xml_whitespace)
    }
    let mut rest = text;
    let mut version = None;
    if let Some((number, after)) = part(rest, "version") {
        let digits = number.strip_prefix("1.").unwrap_or_default();
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        version = Some(number);
        rest = after;
    }
    let (encoding, rest) = part(rest, "encoding")?;
    let is_valid = encoding.starts_with(|c: char| c.is_ascii_alphabetic())
        && encoding.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && trim_start(rest).is_empty();
    is_valid.then_some(version)
}

const WRAPPER: &str = "nimloth-fragment-wrapper";

/// An error in a fragment, without the element around it. `added` is the length of what was put before it on the
/// same line, `start` that of the text declaration in `text`.
fn fragment_error(e: &Error, added: usize, text: &str, start: usize) -> Error {
    if must_pass(e) {
        return e.clone();
    }
    let between = |start: &str, end: &str| e.message().strip_prefix(start).and_then(|m| m.strip_suffix(end));
    let message = if let Some(name) = between(&format!("end tag </{WRAPPER}> does not match start tag <"), ">") {
        Cow::Owned(format!("element <{name}> is not closed"))
    } else if let Some(name) = between("end tag </", &format!("> does not match start tag <{WRAPPER}>")) {
        Cow::Owned(format!("unexpected end tag </{name}>"))
    } else {
        Cow::Borrowed(e.message())
    };
    let first = Span::new(start, start).location(text);
    // What is missing at the end is only noticed after it.
    let end = Span::new(text.len(), text.len()).location(text);
    let location = e.location().map(|l| Location {
        line: l.line + first.line - 1,
        column: match l.line {
            1 => (l.column + first.column).saturating_sub(added + 1).max(1),
            _ => l.column,
        },
    });
    let location = location.map(|l| if (l.line, l.column) > (end.line, end.column) { end } else { l });
    not_xml(&message, location)
}

fn fn_parse_xml_fragment(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let Some(text) = opt_string(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let (body, version) = strip_text_declaration(&text)?;
    let version = if version == Some("1.1") { "<?xml version='1.1'?>" } else { "" };
    let before = format!("{version}<{WRAPPER}>");
    let wrapped = format!("{before}{body}</{WRAPPER}>");
    let parsed = nimloth_xml::parse_str_within(&wrapped, &ParseOptions::default(), ctx.budget())
        .map_err(|e| fragment_error(&e, before.len(), &text, text.len() - body.len()))?;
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
