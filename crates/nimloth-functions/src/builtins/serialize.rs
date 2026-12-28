//! `fn:serialize` (F&O 3.1 §14.1.3).

use std::collections::{HashMap, HashSet};

use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::{AtomicValue, Error, Item, Node, NodeKind, QName, Result, Sequence, namespaces};
use nimloth_xml::{Method, Normalization, OutputParams, serialize_sequence_within};

use super::Registrar;
use super::json::option;
use super::util::string_result;
use crate::context::FunctionContext;
use crate::unicode::{NormalizationForm, is_composing, normalize};

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("serialize", &["item()*"], "xs:string", fn_serialize);
    r.add("serialize", &["item()*", "item()?"], "xs:string", fn_serialize);
}

/// Names of parameters.
pub(crate) type Seen = HashSet<(Option<String>, String)>;

/// Parameters plus the name of the normalization form.
struct Parameters {
    output: OutputParams,
    normalization: Option<String>,
}

fn invalid_value(name: &str, value: &str) -> Error {
    Error::new("SEPM0016", format!("invalid value '{value}' for serialization parameter {name}"))
}

fn method(name: &str, value: &AtomicValue) -> Result<Method> {
    match value.plain() {
        // Methods in a namespace are implementation-defined (Nimloth has
        // none); a QName in no namespace is not allowed.
        AtomicValue::QName(q) => Err(Error::new("SEPM0016", format!("unsupported output method {}", q.eqname()))),
        other => {
            let text = other.string_value();
            Method::from_name(text.trim_matches(is_xml_whitespace)).ok_or_else(|| invalid_value(name, &text))
        }
    }
}

fn first_atomic(seq: &Sequence) -> Option<&AtomicValue> {
    match seq.first() {
        Some(Item::Atomic(a)) => Some(a),
        _ => None,
    }
}

fn boolean(seq: &Sequence) -> bool {
    matches!(first_atomic(seq).map(AtomicValue::plain), Some(AtomicValue::Boolean(true)))
}

fn string(seq: &Sequence) -> Option<String> {
    first_atomic(seq).map(AtomicValue::string_value)
}

fn qnames(seq: &Sequence) -> Vec<QName> {
    seq.iter()
        .filter_map(|i| match i {
            Item::Atomic(a) => match a.plain() {
                AtomicValue::QName(q) => Some(q.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Parameters given as a map (§14.1.3, Table 1).
pub(crate) fn from_map(ctx: &dyn FunctionContext, options: &Sequence, p: &mut OutputParams) -> Result<Option<String>> {
    let mut normalization = None;
    let get = |name: &str, ty: &str| option(ctx, Some(options), name, ty);
    if let Some(v) = get("method", "xs:anyAtomicType?")? {
        if let Some(a) = first_atomic(&v) {
            p.method = method("method", a)?;
        }
    }
    if let Some(v) = get("json-node-output-method", "xs:anyAtomicType?")? {
        if let Some(a) = first_atomic(&v) {
            p.json_node_output_method = method("json-node-output-method", a)?;
        }
    }
    for (name, slot) in [
        ("allow-duplicate-names", &mut p.allow_duplicate_names as &mut bool),
        ("escape-uri-attributes", &mut p.escape_uri_attributes),
        ("include-content-type", &mut p.include_content_type),
        ("indent", &mut p.indent),
        ("omit-xml-declaration", &mut p.omit_xml_declaration),
        ("undeclare-prefixes", &mut p.undeclare_prefixes),
    ] {
        if let Some(v) = get(name, "xs:boolean?")? {
            if !v.is_empty() {
                *slot = boolean(&v);
            }
        }
    }
    if let Some(v) = get("byte-order-mark", "xs:boolean?")? {
        // The result is a string, which has no byte order mark.
        p.byte_order_mark = first_atomic(&v).map(|_| boolean(&v));
    }
    if let Some(v) = get("standalone", "xs:boolean?")? {
        p.standalone = first_atomic(&v).map(|_| boolean(&v));
    }
    for (name, slot) in [
        ("doctype-public", &mut p.doctype_public),
        ("doctype-system", &mut p.doctype_system),
        ("item-separator", &mut p.item_separator),
        ("media-type", &mut p.media_type),
        ("version", &mut p.version),
    ] {
        if let Some(v) = get(name, "xs:string?")? {
            *slot = string(&v);
        }
    }
    if let Some(version) = &mut p.version {
        *version = version.trim_matches(is_xml_whitespace).to_owned();
    }
    if let Some(v) = get("encoding", "xs:string?")? {
        if let Some(e) = string(&v) {
            p.encoding = e;
        }
    }
    if let Some(v) = get("html-version", "xs:decimal?")? {
        p.html_version = string(&v);
    }
    if let Some(v) = get("normalization-form", "xs:string?")? {
        normalization = string(&v);
    }
    if let Some(v) = get("cdata-section-elements", "xs:QName*")? {
        p.cdata_section_elements = qnames(&v);
    }
    if let Some(v) = get("suppress-indentation", "xs:QName*")? {
        p.suppress_indentation = qnames(&v);
    }
    if let Some(v) = get("use-character-maps", "map(xs:string, xs:string)?")? {
        if let Some(Item::Map(m)) = v.first() {
            for (k, value) in m.entries() {
                let key = k.string_value();
                let mut chars = key.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else {
                    return Err(invalid_value("use-character-maps", &key));
                };
                p.character_map.insert(c, value.first().map(Item::string_value).transpose()?.unwrap_or_default());
            }
        }
    }
    Ok(normalization)
}

fn element_error(message: impl Into<String>) -> Error {
    Error::new("SEPM0017", message.into())
}

fn yes_no(name: &str, value: &str) -> Result<bool> {
    match value.trim_matches(is_xml_whitespace) {
        "yes" | "true" | "1" => Ok(true),
        "no" | "false" | "0" => Ok(false),
        other => Err(element_error(format!("invalid value '{other}' for {name}"))),
    }
}

/// Resolves whitespace-separated (EQ)names against the element's
/// in-scope namespaces. Unprefixed names are in the default namespace.
fn element_qnames(node: &Node, value: &str) -> Result<Vec<QName>> {
    let mut out = Vec::new();
    for token in value.split_whitespace() {
        if let Some(rest) = token.strip_prefix("Q{") {
            let (uri, local) = rest.split_once('}').ok_or_else(|| element_error(format!("invalid name {token}")))?;
            out.push(QName::new(if uri.is_empty() { None } else { Some(uri) }, local));
        } else if let Some((prefix, local)) = token.split_once(':') {
            let uri = node
                .lookup_namespace(Some(prefix))
                .ok_or_else(|| element_error(format!("unbound prefix in {token}")))?;
            out.push(QName::with_prefix(Some(prefix), Some(&uri), local));
        } else {
            out.push(QName::new(node.lookup_namespace(None).as_deref().filter(|uri| !uri.is_empty()), token));
        }
    }
    Ok(out)
}

/// Parameters given as an `output:serialization-parameters` element, which
/// replace those in `p`. `seen` gets their names.
pub(crate) fn from_element(root: &Node, p: &mut OutputParams, seen: &mut Seen) -> Result<Option<String>> {
    let output_ns = Some(namespaces::OUTPUT);
    if root.kind() != NodeKind::Element
        || root.name().is_none_or(|n| n.namespace() != output_ns || n.local_name() != "serialization-parameters")
    {
        return Err(Error::new("XPTY0004", "expected an output:serialization-parameters element"));
    }
    if root.attributes().any(|a| a.name().is_some_and(|n| n.namespace().is_none())) {
        return Err(element_error("unexpected attribute on serialization-parameters"));
    }
    let mut normalization = None;
    for child in root.children().filter(|c| c.kind() == NodeKind::Element) {
        let Some(name) = child.name() else { continue };
        if name.namespace().is_none() {
            return Err(element_error(format!("unexpected element {}", name.local_name())));
        }
        let local = name.local_name().to_owned();
        let is_output = name.namespace() == output_ns;
        if !seen.insert((name.namespace().map(str::to_owned), local.clone())) {
            return Err(Error::new("SEPM0019", format!("duplicate serialization parameter {local}")));
        }
        if !is_output {
            // Extension parameters in other namespaces are ignored.
            continue;
        }
        for a in child.attributes() {
            if a.name().is_some_and(|n| n.namespace().is_none() && n.local_name() != "value") {
                return Err(element_error(format!("unexpected attribute on {local}")));
            }
        }
        let value = child.attribute(None, "value").map(|a| a.string_value());
        if local == "use-character-maps" {
            if value.is_some() {
                return Err(element_error("use-character-maps takes character-map children"));
            }
            let mut mapped = HashMap::new();
            for m in child.children().filter(|c| c.kind() == NodeKind::Element) {
                if m.name().is_none_or(|n| n.namespace() != output_ns || n.local_name() != "character-map") {
                    return Err(element_error("expected output:character-map"));
                }
                if m.attributes().any(|a| {
                    a.name().is_some_and(|n| {
                        n.namespace().is_none() && !matches!(n.local_name(), "character" | "map-string")
                    })
                }) {
                    return Err(element_error("unexpected attribute on character-map"));
                }
                let character = m.attribute(None, "character").map(|a| a.string_value());
                let map_string = m.attribute(None, "map-string").map(|a| a.string_value());
                let (Some(character), Some(map_string)) = (character, map_string) else {
                    return Err(element_error("character-map needs character and map-string"));
                };
                let mut chars = character.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else {
                    return Err(element_error("character must be a single character"));
                };
                if mapped.insert(c, map_string).is_some() {
                    return Err(Error::new("SEPM0018", format!("character '{c}' is mapped twice")));
                }
            }
            p.character_map.extend(mapped);
            continue;
        }
        let value = value.ok_or_else(|| element_error(format!("{local} needs a value attribute")))?;
        match local.as_str() {
            "method" | "json-node-output-method" => {
                let v = value.trim_matches(is_xml_whitespace);
                let v = v.strip_prefix("Q{}").unwrap_or(v);
                let m = if v.contains(':') {
                    return Err(Error::new("SEPM0016", format!("unsupported output method {v}")));
                } else {
                    Method::from_name(v).ok_or_else(|| element_error(format!("invalid method '{v}'")))?
                };
                if local == "method" {
                    p.method = m;
                } else {
                    p.json_node_output_method = m;
                }
            }
            "allow-duplicate-names" => p.allow_duplicate_names = yes_no(&local, &value)?,
            "byte-order-mark" => p.byte_order_mark = Some(yes_no(&local, &value)?),
            "escape-uri-attributes" => p.escape_uri_attributes = yes_no(&local, &value)?,
            "include-content-type" => p.include_content_type = yes_no(&local, &value)?,
            "indent" => p.indent = yes_no(&local, &value)?,
            "omit-xml-declaration" => p.omit_xml_declaration = yes_no(&local, &value)?,
            "undeclare-prefixes" => p.undeclare_prefixes = yes_no(&local, &value)?,
            "standalone" => {
                p.standalone =
                    if value.trim_matches(is_xml_whitespace) == "omit" { None } else { Some(yes_no(&local, &value)?) };
            }
            "doctype-public" => p.doctype_public = Some(value),
            "doctype-system" => p.doctype_system = Some(value),
            "encoding" => p.encoding = value.trim_matches(is_xml_whitespace).to_owned(),
            "html-version" => p.html_version = Some(value.trim_matches(is_xml_whitespace).to_owned()),
            "item-separator" => p.item_separator = Some(value),
            "media-type" => p.media_type = Some(value),
            "normalization-form" => normalization = Some(value.trim_matches(is_xml_whitespace).to_owned()),
            "version" => p.version = Some(value.trim_matches(is_xml_whitespace).to_owned()),
            "cdata-section-elements" => p.cdata_section_elements = element_qnames(&child, &value)?,
            "suppress-indentation" => p.suppress_indentation = element_qnames(&child, &value)?,
            other => return Err(element_error(format!("unknown serialization parameter {other}"))),
        }
    }
    Ok(normalization)
}

fn fn_serialize(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let params = match a.get(1).and_then(Sequence::first) {
        None => Parameters { output: OutputParams::default(), normalization: None },
        Some(Item::Map(_)) => {
            let mut output = OutputParams::default();
            let normalization = from_map(ctx, &a[1], &mut output)?;
            Parameters { output, normalization }
        }
        Some(Item::Node(n)) => {
            let mut output = OutputParams::default();
            let normalization = from_element(n, &mut output, &mut Seen::new())?;
            Parameters { output, normalization }
        }
        Some(_) => return Err(Error::new("XPTY0004", "serialization parameters must be a map or an element")),
    };
    let mut output = params.output;
    output.max_length = ctx.limits().max_string_length;
    output.normalize_nfc = Some(|s| normalize(s, NormalizationForm::Nfc));
    // A zero-length identifier means "absent" (§14.7.3).
    output.doctype_public = output.doctype_public.filter(|v| !v.is_empty());
    output.doctype_system = output.doctype_system.filter(|v| !v.is_empty());
    if matches!(output.json_node_output_method, Method::Json | Method::Adaptive) {
        return Err(invalid_value("json-node-output-method", "json or adaptive"));
    }
    output.normalization = match params.normalization.as_deref() {
        Some(form) => normalization(form)?,
        None => None,
    };
    string_result(ctx, serialize_sequence_within(a[0].as_slice(), &output, ctx.budget())?)
}

/// `normalization-form` (Serialization 3.1 §5.1.9).
pub(crate) fn normalization(form: &str) -> Result<Option<Normalization>> {
    let normalize: fn(&str) -> String = match form.to_ascii_uppercase().as_str() {
        "NONE" | "" => return Ok(None),
        "NFC" | "FULLY-NORMALIZED" => |s| normalize(s, NormalizationForm::Nfc),
        "NFD" => |s| normalize(s, NormalizationForm::Nfd),
        "NFKC" => |s| normalize(s, NormalizationForm::Nfkc),
        "NFKD" => |s| normalize(s, NormalizationForm::Nfkd),
        other => return Err(Error::new("SESU0011", format!("unsupported normalization form {other}"))),
    };
    let composing: Option<fn(char) -> bool> = form.eq_ignore_ascii_case("fully-normalized").then_some(is_composing);
    Ok(Some(Normalization { normalize, composing }))
}
