//! JSON functions: `fn:parse-json`, `fn:json-to-xml` and `fn:xml-to-json`
//! (F&O 3.1 §17.5).

use std::collections::HashSet;

use nimloth_xdm::chars::trim_xml_whitespace;
use nimloth_xdm::{
    AtomicType, AtomicValue, DocumentBuilder, Error, Item, Node, NodeKind, QName, Result, Sequence, XdmArray, XdmMap,
    namespaces,
};

use super::Registrar;
use super::util::{opt_node, opt_string};
use crate::context::FunctionContext;
use crate::conversion::convert_builtin_argument;
use crate::json::{self, Event, JsonString, Unit, escape_sequence, is_special};
use crate::signature::parse_sequence_type;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("parse-json", &["xs:string?"], "item()?", parse_json);
    r.add("parse-json", &["xs:string?", "map(*)"], "item()?", parse_json);
    r.add("json-to-xml", &["xs:string?"], "document-node()?", fn_json_to_xml);
    r.add("json-to-xml", &["xs:string?", "map(*)"], "document-node()?", fn_json_to_xml);
    r.add("xml-to-json", &["node()?"], "xs:string?", fn_xml_to_json);
    r.add("xml-to-json", &["node()?", "map(*)"], "xs:string?", fn_xml_to_json);
}

/// The value of an option, converted to `ty` with the function conversion
/// rules (§1.5: wrong types raise `XPTY0004`).
pub(crate) fn option(
    ctx: &dyn FunctionContext,
    options: Option<&Sequence>,
    name: &str,
    ty: &str,
) -> Result<Option<Sequence>> {
    let Some(Item::Map(map)) = options.and_then(Sequence::first) else {
        return Ok(None);
    };
    let Some(value) = map.get(&AtomicValue::string(name)) else {
        return Ok(None);
    };
    let ty = parse_sequence_type(ty).ok_or_else(|| Error::new("FOER0000", "bad option type"))?;
    convert_builtin_argument(value.clone(), &ty, ctx.limits(), ctx.budget()).map(Some).map_err(|e| {
        if e.is("XPTY0004") { Error::new("XPTY0004", format!("option '{name}': {}", e.message())) } else { e }
    })
}

pub(crate) fn bool_option(
    ctx: &dyn FunctionContext,
    options: Option<&Sequence>,
    name: &str,
    default: bool,
) -> Result<bool> {
    Ok(match option(ctx, options, name, "xs:boolean")? {
        Some(v) => matches!(v.first(), Some(Item::Atomic(a)) if matches!(a.plain(), AtomicValue::Boolean(true))),
        None => default,
    })
}

fn string_option(ctx: &dyn FunctionContext, options: Option<&Sequence>, name: &str) -> Result<Option<String>> {
    Ok(option(ctx, options, name, "xs:string")?.and_then(|v| v.first().and_then(|i| i.string_value().ok())))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Duplicates {
    Reject,
    UseFirst,
    UseLast,
    Retain,
}

/// Options shared by `parse-json` and `json-to-xml`.
struct JsonOptions {
    liberal: bool,
    escape: bool,
    fallback: Option<Item>,
    duplicates: Duplicates,
    validate: bool,
}

fn json_options(ctx: &dyn FunctionContext, options: Option<&Sequence>, xml: bool) -> Result<JsonOptions> {
    let liberal = bool_option(ctx, options, "liberal", false)?;
    let escape = bool_option(ctx, options, "escape", false)?;
    let fallback =
        option(ctx, options, "fallback", "function(xs:string) as xs:string")?.and_then(|v| v.first().cloned());
    if escape && fallback.is_some() {
        return Err(Error::new("FOJS0005", "the 'escape' and 'fallback' options cannot be combined"));
    }
    let validate = if xml { bool_option(ctx, options, "validate", false)? } else { false };
    let duplicates = match string_option(ctx, options, "duplicates")?.as_deref() {
        None if xml && !validate => Duplicates::Retain,
        None if xml => Duplicates::Reject,
        None => Duplicates::UseFirst,
        Some("reject") => Duplicates::Reject,
        Some("use-first") => Duplicates::UseFirst,
        Some("use-last") if !xml => Duplicates::UseLast,
        Some("retain") if xml && !validate => Duplicates::Retain,
        Some(other) => {
            return Err(Error::new("FOJS0005", format!("invalid value '{other}' for the 'duplicates' option")));
        }
    };
    Ok(JsonOptions { liberal, escape, fallback, duplicates, validate })
}

/// Renders a decoded JSON string according to the `escape` and `fallback`
/// options (§17.5.1).
fn render(ctx: &mut dyn FunctionContext, s: &JsonString, options: &JsonOptions) -> Result<String> {
    let mut out = String::with_capacity(s.len());
    for unit in s {
        match unit {
            Unit::Char(c, _) if options.escape && is_special(*c) => out.push_str(&escape_sequence(u32::from(*c))),
            Unit::Char(c, _) => out.push(*c),
            Unit::Invalid(code, _) if options.escape => out.push_str(&escape_sequence(*code)),
            Unit::Invalid(_, written) => match &options.fallback {
                Some(f) => {
                    let replacement = ctx.call_function(f, vec![Sequence::from(written.as_str())])?;
                    out.push_str(&replacement.first().map(Item::string_value).transpose()?.unwrap_or_default());
                }
                None => out.push('\u{FFFD}'),
            },
        }
    }
    Ok(out)
}

enum Frame {
    Map { map: XdmMap, key: Option<String> },
    Array(Vec<Sequence>),
}

/// Skips the value after a duplicate key (`use-first`).
#[derive(Default)]
struct Skipper {
    pending: bool,
    depth: usize,
}

impl Skipper {
    /// Whether the event belongs to a skipped value.
    fn skip(&mut self, event: &Event) -> bool {
        if self.depth > 0 {
            match event {
                Event::StartObject | Event::StartArray => self.depth += 1,
                Event::EndObject | Event::EndArray => self.depth -= 1,
                _ => {}
            }
            return true;
        }
        if self.pending {
            self.pending = false;
            if matches!(event, Event::StartObject | Event::StartArray) {
                self.depth = 1;
            }
            return true;
        }
        false
    }
}

fn duplicate_key(key: &str) -> Error {
    Error::new("FOJS0003", format!("duplicate key '{key}' in a JSON object"))
}

pub(super) fn parse_json(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let options = json_options(ctx, a.get(1), false)?;
    let Some(text) = opt_string(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let mut stack: Vec<Frame> = Vec::new();
    let mut result: Option<Sequence> = None;
    let mut skipper = Skipper::default();
    json::parse(&text, options.liberal, ctx.xml_version(), &mut |event| {
        if skipper.skip(&event) {
            return Ok(());
        }
        let value = match event {
            Event::StartObject => {
                stack.push(Frame::Map { map: XdmMap::new(), key: None });
                return Ok(());
            }
            Event::StartArray => {
                stack.push(Frame::Array(Vec::new()));
                return Ok(());
            }
            Event::Key(k) => {
                let key = render(ctx, &k, &options)?;
                if let Some(Frame::Map { map, key: slot }) = stack.last_mut() {
                    if map.contains(&AtomicValue::string(key.as_str())) {
                        match options.duplicates {
                            Duplicates::Reject => return Err(duplicate_key(&key)),
                            Duplicates::UseFirst | Duplicates::Retain => skipper.pending = true,
                            Duplicates::UseLast => {}
                        }
                    }
                    *slot = Some(key);
                }
                return Ok(());
            }
            Event::EndObject => match stack.pop() {
                Some(Frame::Map { map, .. }) => Sequence::from(map),
                _ => Sequence::empty(),
            },
            Event::EndArray => match stack.pop() {
                Some(Frame::Array(members)) => Sequence::from(XdmArray::new(members)),
                _ => Sequence::empty(),
            },
            Event::String(s) => Sequence::from(render(ctx, &s, &options)?.as_str()),
            Event::Number(n) => {
                Sequence::from(Item::Atomic(nimloth_xdm::atomic::cast_from_str(&n, AtomicType::Double)?))
            }
            Event::Boolean(b) => Sequence::from(b),
            Event::Null => Sequence::empty(),
        };
        match stack.last_mut() {
            Some(Frame::Map { map, key }) => {
                if let Some(k) = key.take() {
                    map.insert(AtomicValue::string(k.as_str()), value);
                }
            }
            Some(Frame::Array(members)) => members.push(value),
            None => result = Some(value),
        }
        Ok(())
    })?;
    Ok(result.unwrap_or_default())
}

fn fn_name(local: &str) -> QName {
    QName::new(Some(namespaces::FN), local)
}

fn fn_json_to_xml(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let options = json_options(ctx, a.get(1), true)?;
    if options.validate && ctx.schema().is_none() {
        return Err(Error::new("FOJS0004", "validation requires a schema (see XPathBuilder::schema)"));
    }
    let Some(text) = opt_string(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let mut b = DocumentBuilder::new();
    if let Some(base) = ctx.static_base_uri() {
        b.set_base_uri(base);
    }
    // Per open object: the keys seen so far; per open container: whether
    // it is an object, and the key of the next member.
    let mut keys: Vec<Option<HashSet<String>>> = Vec::new();
    let mut pending_key: Option<(String, bool)> = None;
    let mut skipper = Skipper::default();
    json::parse(&text, options.liberal, ctx.xml_version(), &mut |event| {
        if skipper.skip(&event) {
            return Ok(());
        }
        let (name, content): (&str, Option<(String, bool)>) = match event {
            Event::Key(k) => {
                let key = render(ctx, &k, &options)?;
                if let Some(Some(seen)) = keys.last_mut() {
                    if !seen.insert(key.clone()) {
                        match options.duplicates {
                            Duplicates::Reject => return Err(duplicate_key(&key)),
                            Duplicates::UseFirst | Duplicates::UseLast => {
                                skipper.pending = true;
                                return Ok(());
                            }
                            Duplicates::Retain => {}
                        }
                    }
                }
                let escaped = options.escape && key.contains('\\');
                pending_key = Some((key, escaped));
                return Ok(());
            }
            Event::EndObject | Event::EndArray => {
                keys.pop();
                return b.end_element();
            }
            Event::StartObject => ("map", None),
            Event::StartArray => ("array", None),
            Event::String(s) => {
                let text = render(ctx, &s, &options)?;
                let escaped = options.escape && text.contains('\\');
                ("string", Some((text, escaped)))
            }
            Event::Number(n) => ("number", Some((n, false))),
            Event::Boolean(v) => ("boolean", Some((v.to_string(), false))),
            Event::Null => ("null", Some((String::new(), false))),
        };
        let declarations: &[(Option<&str>, &str)] = if keys.is_empty() { &[(None, namespaces::FN)] } else { &[] };
        b.start_element(fn_name(name), declarations)?;
        if let Some((key, escaped)) = pending_key.take() {
            b.attribute(QName::local("key"), &key)?;
            if escaped {
                b.attribute(QName::local("escaped-key"), "true")?;
            }
        }
        match content {
            Some((text, escaped)) => {
                if escaped {
                    b.attribute(QName::local("escaped"), "true")?;
                }
                b.text(&text);
                b.end_element()?;
            }
            None => keys.push(if name == "map" { Some(HashSet::new()) } else { None }),
        }
        Ok(())
    })?;
    let mut doc = b.finish()?;
    if let (true, Some(schema)) = (options.validate, ctx.schema()) {
        doc = schema.validate_function_result(&doc)?;
    }
    Ok(Sequence::from(Item::Node(doc.root())))
}

fn invalid_xml(message: impl Into<String>) -> Error {
    Error::new("FOJS0006", message.into())
}

/// Escapes a string for JSON output. With `escaped`, the text already
/// contains JSON escape sequences, which are validated and kept.
fn json_string(text: &str, escaped: bool, out: &mut String) -> Result<()> {
    out.push('"');
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && escaped {
            let next = chars.get(i + 1).copied();
            match next {
                Some('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') => {
                    out.push('\\');
                    out.push(next.unwrap_or('\\'));
                    i += 2;
                }
                Some('u') if chars.get(i + 2..i + 6).is_some_and(|h| h.iter().all(char::is_ascii_hexdigit)) => {
                    out.extend(&chars[i..i + 6]);
                    i += 6;
                }
                _ => return Err(Error::new("FOJS0007", format!("invalid JSON escape sequence in '{text}'"))),
            }
            continue;
        }
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' => out.push_str("\\/"),
            c if matches!(u32::from(c), 0..=0x1F | 0x7F..=0x9F) => out.push_str(&escape_sequence(u32::from(c))),
            c => out.push(c),
        }
        i += 1;
    }
    out.push('"');
    Ok(())
}

/// The value of a key as it is written in JSON, with its quotes (for duplicate detection): characters, and the codes
/// that are none.
fn unescape_key(quoted: &str) -> Vec<u32> {
    let mut units = Vec::new();
    // All that JSON can have, so that keys are the same however they are escaped.
    let _ = json::parse(quoted, false, nimloth_xdm::XmlVersion::V1_1, &mut |e| {
        if let Event::String(s) = e {
            units = s;
        }
        Ok(())
    });
    units
        .iter()
        .map(|u| match u {
            Unit::Char(c, _) => u32::from(*c),
            Unit::Invalid(code, _) => *code,
        })
        .collect()
}

fn boolean_attribute(node: &Node, name: &str) -> Result<bool> {
    match node.attribute(None, name) {
        None => Ok(false),
        Some(a) => match trim_xml_whitespace(&a.string_value()) {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            other => Err(invalid_xml(format!("invalid value '{other}' for the {name} attribute"))),
        },
    }
}

/// The JSON kind of an element in the `fn` namespace.
fn json_kind(node: &Node) -> Result<&'static str> {
    let name = node.name().filter(|n| n.namespace() == Some(namespaces::FN));
    let kind = match name.map(|n| n.local_name()) {
        Some("map") => "map",
        Some("array") => "array",
        Some("string") => "string",
        Some("number") => "number",
        Some("boolean") => "boolean",
        Some("null") => "null",
        _ => {
            return Err(invalid_xml(format!(
                "unexpected element {}",
                node.name().map(|n| n.lexical()).unwrap_or_default()
            )));
        }
    };
    for attr in node.attributes() {
        let Some(name) = attr.name() else { continue };
        match name.namespace() {
            // The schema has `escaped` for strings only, but the tests of the W3C also want it for others (bug 29917).
            None if matches!(name.local_name(), "key" | "escaped" | "escaped-key") => {}
            None => return Err(invalid_xml(format!("unexpected attribute {}", name.local_name()))),
            Some(ns) if ns == namespaces::FN => {
                return Err(invalid_xml(format!("unexpected attribute {}", name.lexical())));
            }
            Some(_) => {}
        }
    }
    boolean_attribute(node, "escaped")?;
    Ok(kind)
}

/// The text content of a leaf element (comments and processing
/// instructions are ignored; child elements are errors).
fn leaf_text(node: &Node) -> Result<String> {
    let mut text = String::new();
    for child in node.children() {
        match child.kind() {
            NodeKind::Element => return Err(invalid_xml("unexpected child element")),
            NodeKind::Text => text.push_str(&child.string_value()),
            _ => {}
        }
    }
    Ok(text)
}

/// The element children of a map or array (whitespace text, comments and
/// processing instructions are ignored).
fn member_elements(node: &Node) -> Result<Vec<Node>> {
    let mut out = Vec::new();
    for child in node.children() {
        match child.kind() {
            NodeKind::Element => out.push(child),
            NodeKind::Text if !child.string_value().trim_matches([' ', '\t', '\n', '\r']).is_empty() => {
                return Err(invalid_xml("unexpected text in a map or array"));
            }
            _ => {}
        }
    }
    Ok(out)
}

enum Task {
    Value(Node),
    Text(String),
}

fn xml_to_json(root: &Node) -> Result<String> {
    let mut out = String::new();
    let mut tasks = vec![Task::Value(root.clone())];
    while let Some(task) = tasks.pop() {
        let node = match task {
            Task::Text(t) => {
                out.push_str(&t);
                continue;
            }
            Task::Value(n) => n,
        };
        match json_kind(&node)? {
            "null" => {
                // Its content is empty in the schema, so that not even white space is permitted.
                if !leaf_text(&node)?.is_empty() {
                    return Err(invalid_xml("a null element must be empty"));
                }
                out.push_str("null");
            }
            "boolean" => {
                let text = leaf_text(&node)?;
                let value = nimloth_xdm::atomic::cast_from_str(trim_xml_whitespace(&text), AtomicType::Boolean)
                    .map_err(|_| invalid_xml(format!("invalid boolean '{text}'")))?;
                out.push_str(&value.string_value());
            }
            "number" => {
                let text = leaf_text(&node)?;
                match nimloth_xdm::atomic::cast_from_str(trim_xml_whitespace(&text), AtomicType::Double) {
                    Ok(AtomicValue::Double(d)) if d.is_finite() => {
                        out.push_str(&AtomicValue::Double(d).string_value());
                    }
                    _ => return Err(invalid_xml(format!("invalid number '{text}'"))),
                }
            }
            "string" => json_string(&leaf_text(&node)?, boolean_attribute(&node, "escaped")?, &mut out)?,
            kind => {
                let is_map = kind == "map";
                let members = member_elements(&node)?;
                out.push(if is_map { '{' } else { '[' });
                tasks.push(Task::Text(if is_map { "}" } else { "]" }.to_owned()));
                let mut seen = HashSet::new();
                let mut keyed = Vec::with_capacity(members.len());
                for m in &members {
                    json_kind(m)?;
                    if is_map {
                        let key = m.attribute(None, "key").ok_or_else(|| invalid_xml("a map member needs a key"))?;
                        let key = key.string_value();
                        let escaped = boolean_attribute(m, "escaped-key")?;
                        let mut rendered = String::new();
                        json_string(&key, escaped, &mut rendered)?;
                        let identity =
                            if escaped { unescape_key(&rendered) } else { key.chars().map(u32::from).collect() };
                        if !seen.insert(identity) {
                            return Err(invalid_xml("duplicate key in a map"));
                        }
                        keyed.push(Some(rendered));
                    } else {
                        // Only members of a map have keys (Appendix C.2).
                        if m.attribute(None, "key").is_some() || m.attribute(None, "escaped-key").is_some() {
                            return Err(invalid_xml("an array member cannot have a key"));
                        }
                        keyed.push(None);
                    }
                }
                for (i, (m, key)) in members.iter().zip(keyed).enumerate().rev() {
                    tasks.push(Task::Value(m.clone()));
                    if let Some(k) = key {
                        tasks.push(Task::Text(format!("{k}:")));
                    }
                    if i > 0 {
                        tasks.push(Task::Text(",".to_owned()));
                    }
                }
            }
        }
    }
    Ok(out)
}

fn fn_xml_to_json(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let indent = bool_option(ctx, a.get(1), "indent", false)?;
    let Some(node) = opt_node(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let root = match node.kind() {
        NodeKind::Document => {
            // "exactly one element child and no text node children"
            if node.children().any(|c| c.kind() == NodeKind::Text) {
                return Err(invalid_xml("the document must not contain text outside its element"));
            }
            let elements = member_elements(node)?;
            match elements.as_slice() {
                [e] => e.clone(),
                _ => return Err(invalid_xml("the document must contain exactly one element")),
            }
        }
        NodeKind::Element => node.clone(),
        _ => return Err(invalid_xml("xml-to-json requires a document or element node")),
    };
    let json = xml_to_json(&root)?;
    let json = if indent { nimloth_xml::indent_json(&json, ctx.limits().max_string_length)? } else { json };
    ctx.limits().check_string_length(json.len())?;
    Ok(Sequence::from(json.as_str()))
}
