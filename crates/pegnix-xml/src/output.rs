//! Serialization of XDM sequences (XSLT and XQuery Serialization 3.1):
//! the `xml`, `xhtml`, `html`, `text`, `json` and `adaptive` output
//! methods with the parameters that apply to string output.
//!
//! Every traversal uses an explicit work list, so arbitrarily deep trees
//! and nested maps or arrays cannot overflow the call stack.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;

use pegnix_xdm::chars::{is_public_id_char, is_xml_char, is_xml11_restricted_char};
use pegnix_xdm::node::construct::TreePart;
use pegnix_xdm::{AtomicValue, Error, Item, Node, NodeKind, QName, Result, WorkBudget, namespaces};

/// An output method.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// `xml`
    Xml,
    /// `xhtml`
    Xhtml,
    /// `html`
    Html,
    /// `text`
    Text,
    /// `json`
    Json,
    /// `adaptive`
    Adaptive,
}

impl Method {
    /// The method with the given name, if it is one of the standard ones.
    pub fn from_name(name: &str) -> Option<Method> {
        Some(match name {
            "xml" => Method::Xml,
            "xhtml" => Method::Xhtml,
            "html" => Method::Html,
            "text" => Method::Text,
            "json" => Method::Json,
            "adaptive" => Method::Adaptive,
            _ => return None,
        })
    }
}

/// Unicode normalization of text and attribute values. This crate has no
/// Unicode tables, so that the functions come from outside.
#[derive(Clone, Copy, Debug)]
pub struct Normalization {
    /// Converts a string to the normalization form.
    pub normalize: fn(&str) -> String,
    /// For `fully-normalized`: whether a character is a composing one, with
    /// which no text and no name may begin (`SERE0012`).
    pub composing: Option<fn(char) -> bool>,
}

/// A part of a text or attribute value after character mapping (§4).
enum Run<'s> {
    /// The replacement of a character, which is written as it is.
    Mapped(&'s str),
    /// Normalized characters, which are still to be escaped.
    Text(Cow<'s, str>),
}

/// Serialization parameters (Serialization 3.1 §3).
#[derive(Clone, Debug)]
pub struct OutputParams {
    /// `method`
    pub method: Method,
    /// `indent`
    pub indent: bool,
    /// `omit-xml-declaration`
    pub omit_xml_declaration: bool,
    /// `standalone`: `None` for `omit`.
    pub standalone: Option<bool>,
    /// `version`
    pub version: Option<String>,
    /// `html-version`
    pub html_version: Option<String>,
    /// The version of HTML where neither `html_version` nor `version` says it;
    /// `None` is 5. This is no parameter of the specification, which leaves the
    /// default to implementations.
    pub default_html_version: Option<String>,
    /// `encoding`
    pub encoding: String,
    /// `byte-order-mark`, for output as bytes. `None` writes one for UTF-16
    /// and UTF-32 only: XML 1.0 requires it for UTF-16. It is ignored for
    /// encodings that have none, such as UTF-16LE.
    pub byte_order_mark: Option<bool>,
    /// `doctype-system`
    pub doctype_system: Option<String>,
    /// `doctype-public`
    pub doctype_public: Option<String>,
    /// `cdata-section-elements`
    pub cdata_section_elements: Vec<QName>,
    /// `suppress-indentation`
    pub suppress_indentation: Vec<QName>,
    /// `item-separator`
    pub item_separator: Option<String>,
    /// `use-character-maps`
    pub character_map: HashMap<char, String>,
    /// `allow-duplicate-names`
    pub allow_duplicate_names: bool,
    /// `json-node-output-method`
    pub json_node_output_method: Method,
    /// `include-content-type`
    pub include_content_type: bool,
    /// `media-type`
    pub media_type: Option<String>,
    /// `escape-uri-attributes`
    pub escape_uri_attributes: bool,
    /// `undeclare-prefixes`
    pub undeclare_prefixes: bool,
    /// `normalization-form`: `None` for `none`.
    pub normalization: Option<Normalization>,
    /// Maximum length of the output in bytes (`XPDY0130` beyond).
    pub max_length: usize,
    /// NFC normalization, applied to URI attributes before they are
    /// escaped (`escape-uri-attributes`). This crate has no Unicode tables;
    /// without a function the values are escaped as they are.
    pub normalize_nfc: Option<fn(&str) -> String>,
}

impl Default for OutputParams {
    fn default() -> Self {
        Self {
            method: Method::Xml,
            indent: false,
            omit_xml_declaration: true,
            standalone: None,
            version: None,
            html_version: None,
            default_html_version: None,
            encoding: "UTF-8".to_owned(),
            byte_order_mark: None,
            doctype_system: None,
            doctype_public: None,
            cdata_section_elements: Vec::new(),
            suppress_indentation: Vec::new(),
            item_separator: None,
            character_map: HashMap::new(),
            allow_duplicate_names: false,
            json_node_output_method: Method::Xml,
            include_content_type: true,
            media_type: None,
            escape_uri_attributes: true,
            undeclare_prefixes: false,
            max_length: usize::MAX,
            normalize_nfc: None,
            normalization: None,
        }
    }
}

impl OutputParams {
    /// Character mapping and Unicode normalization (§4, rules c and d).
    fn runs<'s>(&'s self, s: &'s str) -> Vec<Run<'s>> {
        let text = |part: &'s str| Run::Text(self.normalized(part));
        if self.character_map.is_empty() {
            return vec![text(s)];
        }
        let mut runs = Vec::new();
        let mut rest = s;
        while let Some((i, c, mapped)) =
            rest.char_indices().find_map(|(i, c)| Some((i, c, self.character_map.get(&c)?)))
        {
            let (before, from) = rest.split_at(i);
            if !before.is_empty() {
                runs.push(text(before));
            }
            runs.push(Run::Mapped(mapped));
            rest = from.get(c.len_utf8()..).unwrap_or_default();
        }
        if !rest.is_empty() {
            runs.push(text(rest));
        }
        runs
    }

    fn normalized<'s>(&self, s: &'s str) -> Cow<'s, str> {
        self.normalization.map_or(Cow::Borrowed(s), |n| Cow::Owned((n.normalize)(s)))
    }

    /// `SERE0012` if a construct begins with a composing character although
    /// the output must be fully normalized (§5.1.9). Replacements of mapped
    /// characters are not checked.
    fn check_start(&self, s: &str) -> Result<()> {
        let composing = self.normalization.and_then(|n| n.composing);
        match (composing, s.chars().next()) {
            (Some(composing), Some(c)) if composing(c) => {
                Err(Error::new("SERE0012", format!("text begins with the composing character U+{:04X}", u32::from(c))))
            }
            _ => Ok(()),
        }
    }

    /// Runs whose beginning is the beginning of a text.
    fn text_runs<'s>(&'s self, s: &'s str) -> Result<Vec<Run<'s>>> {
        let runs = self.runs(s);
        if let Some(Run::Text(first)) = runs.first() {
            self.check_start(first)?;
        }
        Ok(runs)
    }

    /// Appends a string as the text output method writes it (§8).
    pub(crate) fn plain_text(&self, s: &str, out: &mut String) {
        for run in self.runs(s) {
            out.push_str(match &run {
                Run::Mapped(s) => s,
                Run::Text(s) => s,
            });
        }
    }

    /// Whether the requested HTML version is 5.0: `html-version`, else 5. For
    /// the html method `version` comes before the default (§7.4.1); for
    /// xhtml it is the version of XML.
    fn is_html5(&self) -> bool {
        let version = self.version.as_deref().filter(|_| self.method == Method::Html);
        let requested = self.html_version.as_deref().or(version).or(self.default_html_version.as_deref());
        requested.is_none_or(|v| v.trim().parse::<f64>().is_ok_and(|v| v >= 5.0))
    }

    /// Checks the combinations of parameters of the markup methods
    /// (Serialization 3.1 §5.1.1, §5.1.6, §5.1.8, §7.4.1).
    fn check_markup(&self) -> Result<()> {
        let version = self.version.as_deref().unwrap_or("1.0").trim();
        match self.method {
            Method::Xml | Method::Xhtml => {
                if !matches!(version, "1.0" | "1.1") {
                    return Err(Error::new("SESU0013", format!("unsupported XML version {version}")));
                }
                if self.undeclare_prefixes && version == "1.0" {
                    return Err(Error::new("SEPM0010", "undeclare-prefixes requires XML 1.1"));
                }
                if self.omit_xml_declaration
                    && (self.standalone.is_some() || (version != "1.0" && self.doctype_system.is_some()))
                {
                    return Err(Error::new("SEPM0009", "these parameters require an XML declaration"));
                }
            }
            Method::Html => {
                let requested = self.html_version.as_deref().or(self.version.as_deref());
                let requested = requested.or(self.default_html_version.as_deref()).unwrap_or("5").trim();
                if !requested.parse::<f64>().is_ok_and(|v| (1.0..=5.0).contains(&v)) {
                    return Err(Error::new("SESU0013", format!("unsupported HTML version {requested}")));
                }
            }
            _ => return Ok(()),
        }
        if self.doctype_public.as_ref().is_some_and(|id| !id.chars().all(is_public_id_char)) {
            return Err(Error::new("SEPM0016", "doctype-public has a character that a public identifier cannot have"));
        }
        if self.doctype_system.as_ref().is_some_and(|id| id.contains('"') && id.contains('\'')) {
            return Err(Error::new("SEPM0016", "doctype-system has quotation marks and apostrophes"));
        }
        Ok(())
    }

    /// The output encoding, or an error (`SESU0007`) for encodings Pegnix
    /// does not know.
    fn known_encoding(&self) -> Result<Encoding> {
        match self.encoding.to_ascii_uppercase().replace('_', "-").as_str() {
            "UTF-8" | "UTF8" => Ok(Encoding::Utf8),
            "UTF-16" => Ok(Encoding::Utf16),
            "UTF-16LE" => Ok(Encoding::Utf16Le),
            "UTF-16BE" => Ok(Encoding::Utf16Be),
            "UTF-32" => Ok(Encoding::Utf32),
            "ISO-8859-1" | "LATIN1" | "ISO-LATIN-1" | "L1" => Ok(Encoding::Latin1),
            "US-ASCII" | "ASCII" => Ok(Encoding::Ascii),
            other => Err(Error::new("SESU0007", format!("unsupported encoding {other}"))),
        }
    }

    /// The highest code point the output encoding can represent.
    fn max_char(&self) -> Result<u32> {
        self.known_encoding().map(Encoding::max_char)
    }

    /// Encodes serialized text, with a byte order mark if one is wanted.
    /// UTF-16 and UTF-32 are written with the most significant byte first.
    ///
    /// # Errors
    ///
    /// `SESU0007` for unknown encodings, `SERE0008` for characters that the
    /// encoding cannot represent.
    pub fn encode(&self, text: &str) -> Result<Vec<u8>> {
        const MARK: char = '\u{FEFF}';
        let encoding = self.known_encoding()?;
        let mark = match encoding {
            Encoding::Utf8 => self.byte_order_mark.unwrap_or(false),
            Encoding::Utf16 | Encoding::Utf32 => self.byte_order_mark.unwrap_or(true),
            // Their names already tell the order, so a mark is prohibited.
            Encoding::Utf16Le | Encoding::Utf16Be | Encoding::Latin1 | Encoding::Ascii => false,
        };
        if let Some(c) = text.chars().find(|c| u32::from(*c) > encoding.max_char()) {
            let message = format!("U+{:04X} cannot be represented in {}", u32::from(c), self.encoding);
            return Err(Error::new("SERE0008", message));
        }
        let chars = mark.then_some(MARK).into_iter().chain(text.chars());
        let mut buffer = [0; 2];
        let mut out = Vec::with_capacity(text.len());
        match encoding {
            Encoding::Utf8 => {
                if mark {
                    out.extend_from_slice("\u{FEFF}".as_bytes());
                }
                out.extend_from_slice(text.as_bytes());
            }
            Encoding::Utf16 | Encoding::Utf16Be => {
                for c in chars {
                    out.extend(c.encode_utf16(&mut buffer).iter().flat_map(|u| u.to_be_bytes()));
                }
            }
            Encoding::Utf16Le => {
                for c in chars {
                    out.extend(c.encode_utf16(&mut buffer).iter().flat_map(|u| u.to_le_bytes()));
                }
            }
            Encoding::Utf32 => out.extend(chars.flat_map(|c| u32::from(c).to_be_bytes())),
            // Every character was checked to fit into one byte.
            Encoding::Latin1 | Encoding::Ascii => out.extend(text.chars().filter_map(|c| u8::try_from(c).ok())),
        }
        Ok(out)
    }
}

#[derive(Clone, Copy)]
enum Encoding {
    Utf8,
    /// With a byte order mark, unless it is turned off.
    Utf16,
    Utf16Le,
    Utf16Be,
    Utf32,
    Latin1,
    Ascii,
}

impl Encoding {
    fn max_char(self) -> u32 {
        match self {
            Encoding::Latin1 => 0xFF,
            Encoding::Ascii => 0x7F,
            _ => 0x10FFFF,
        }
    }
}

fn check_length(out: &str, params: &OutputParams) -> Result<()> {
    if out.len() > params.max_length {
        return Err(Error::dynamic_limit(format!(
            "serialized output exceeds the limit of {} bytes",
            params.max_length
        )));
    }
    Ok(())
}

fn not_serializable(what: &str) -> Error {
    Error::new("SENR0001", format!("{what} cannot be serialized with this output method"))
}

/// Serializes a sequence with the given parameters.
pub fn serialize_sequence(items: &[Item], params: &OutputParams) -> Result<String> {
    serialize_sequence_within(items, params, &WorkBudget::unlimited())
}

/// Like [`serialize_sequence`], but gives the bytes in the encoding of the
/// parameters, with a byte order mark if one is wanted.
///
/// # Errors
///
/// Those of [`serialize_sequence`] and [`OutputParams::encode`].
pub fn serialize_to_bytes(items: &[Item], params: &OutputParams) -> Result<Vec<u8>> {
    params.encode(&serialize_sequence(items, params)?)
}

/// Like [`serialize_sequence`], but takes its steps from `budget`.
pub fn serialize_sequence_within(items: &[Item], params: &OutputParams, budget: &WorkBudget) -> Result<String> {
    params.max_char()?;
    match params.method {
        Method::Json => {
            let mut out = String::new();
            match items {
                [] => out.push_str("null"),
                [item] => json_value(item, params, budget, &mut out)?,
                _ => return Err(Error::new("SERE0023", "the JSON output method requires at most one item")),
            }
            if params.indent { indent_json(&out, params.max_length) } else { Ok(out) }
        }
        Method::Adaptive => {
            let separator = params.item_separator.clone().unwrap_or_else(|| "\n".to_owned());
            let mut out = String::new();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(&separator);
                }
                crate::serialize::adaptive(item, &mut out, Some(params), params.max_length, budget)?;
            }
            Ok(out)
        }
        _ => markup(items, params, budget),
    }
}

/// Sequence normalization (Serialization 3.1 §2) followed by markup or
/// text output.
fn markup(items: &[Item], params: &OutputParams, budget: &WorkBudget) -> Result<String> {
    write_markup(items, Writer::new(params), budget)
}

fn write_markup(items: &[Item], mut writer: Writer<'_>, budget: &WorkBudget) -> Result<String> {
    let params = writer.params.clone();
    // Flatten arrays.
    let mut flat: Vec<Item> = Vec::new();
    let mut work: Vec<Item> = items.iter().rev().cloned().collect();
    while let Some(item) = work.pop() {
        budget.spend(1)?;
        match item {
            Item::Array(a) => work.extend(a.members().iter().rev().flat_map(|m| m.iter().rev().cloned())),
            other => flat.push(other),
        }
        if flat.len() > params.max_length {
            return Err(Error::dynamic_limit("too many items to serialize"));
        }
    }
    let mut out = String::new();
    params.check_markup()?;
    if matches!(params.method, Method::Xml | Method::Xhtml)
        && (params.doctype_system.is_some() || params.standalone.is_some())
        && !is_document_entity(&flat)
    {
        return Err(Error::new(
            "SEPM0004",
            "doctype-system and standalone require a document with a single element and no text",
        ));
    }
    declaration(&params, &mut out);
    let mut previous_atomic = false;
    for (i, item) in flat.iter().enumerate() {
        check_length(&out, &params)?;
        if i > 0 {
            if let Some(sep) = &params.item_separator {
                writer.text(sep, &mut out)?;
            }
        }
        match item {
            Item::Atomic(a) => {
                if previous_atomic && params.item_separator.is_none() {
                    writer.text(" ", &mut out)?;
                }
                writer.text(&a.string_value(), &mut out)?;
                previous_atomic = true;
            }
            Item::Node(n) => {
                previous_atomic = false;
                match n.kind() {
                    NodeKind::Attribute => return Err(not_serializable("an attribute node")),
                    NodeKind::Namespace => return Err(not_serializable("a namespace node")),
                    _ => writer.node(n, budget, &mut out)?,
                }
            }
            Item::Map(_) => return Err(not_serializable("a map")),
            Item::Function(_) => return Err(not_serializable("a function item")),
            Item::Array(_) => {}
        }
    }
    writer.flush(&mut out)?;
    Ok(out)
}

/// Writes the XML declaration, if there is to be one.
fn declaration(params: &OutputParams, out: &mut String) {
    if !params.omit_xml_declaration && matches!(params.method, Method::Xml | Method::Xhtml) {
        out.push_str("<?xml version=\"");
        out.push_str(params.version.as_deref().unwrap_or("1.0"));
        out.push_str("\" encoding=\"");
        out.push_str(&params.encoding);
        out.push('"');
        if let Some(s) = params.standalone {
            out.push_str(if s { " standalone=\"yes\"" } else { " standalone=\"no\"" });
        }
        out.push_str("?>");
        if params.indent {
            out.push('\n');
        }
    }
}

/// Writes a document that comes in parts, as [`serialize_to_bytes`] would as a
/// whole.
pub struct PartWriter {
    writer: Writer<'static>,
    /// Whether nothing was written yet.
    first: bool,
}

impl fmt::Debug for PartWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartWriter").field("params", &self.writer.params).finish_non_exhaustive()
    }
}

impl PartWriter {
    /// `None` if these parameters need the document as a whole. That is so for
    /// all methods but `xml` and `text`, for indentation, and for document type
    /// declarations.
    ///
    /// # Errors
    ///
    /// The errors of parameters that [`serialize_to_bytes`] raises.
    pub fn new(params: OutputParams) -> Result<Option<Self>> {
        let divisible = match params.method {
            Method::Text => true,
            Method::Xml => !params.indent && params.doctype_system.is_none() && params.standalone.is_none(),
            _ => false,
        };
        if !divisible || params.item_separator.is_some() {
            return Ok(None);
        }
        params.max_char()?;
        params.check_markup()?;
        Ok(Some(Self { writer: Writer::of(Cow::Owned(params)), first: true }))
    }

    /// Whether a text node can be in several parts.
    pub fn divides_text(&self) -> bool {
        self.writer.cdata.is_empty() || self.writer.params.method == Method::Text
    }

    /// The bytes for the next part.
    ///
    /// # Errors
    ///
    /// Those of [`serialize_to_bytes`].
    pub fn write(&mut self, part: &TreePart, budget: &WorkBudget) -> Result<Vec<u8>> {
        let mut out = String::new();
        if self.first {
            declaration(&self.writer.params, &mut out);
        }
        self.writer.part(part, budget, &mut out)?;
        self.encode(&out)
    }

    /// The bytes that are still left after the last part.
    ///
    /// # Errors
    ///
    /// Those of [`serialize_to_bytes`].
    pub fn finish(mut self) -> Result<Vec<u8>> {
        let mut out = String::new();
        self.writer.flush(&mut out)?;
        self.encode(&out)
    }

    fn encode(&mut self, text: &str) -> Result<Vec<u8>> {
        let mut bytes = self.writer.params.encode(text)?;
        if !std::mem::replace(&mut self.first, false) {
            // There is only one byte order mark.
            let mark = self.writer.params.encode("")?.len();
            bytes.drain(..mark);
        }
        Ok(bytes)
    }
}

/// A node as the adaptive method writes it (§10), with all parameters that it
/// passes on.
pub(crate) fn node_markup(node: &Node, params: &OutputParams, budget: &WorkBudget) -> Result<String> {
    let params = OutputParams { method: Method::Xml, item_separator: None, ..params.clone() };
    let writer = Writer { lenient: true, ..Writer::new(&params) };
    match node.kind() {
        NodeKind::Attribute => {
            let mut out = String::new();
            writer.name(&node.name().map(|n| n.lexical()).unwrap_or_default(), &mut out)?;
            out.push_str("=\"");
            writer.attribute_value(&node.string_value(), &mut out)?;
            out.push('"');
            Ok(out)
        }
        NodeKind::Namespace => Ok(crate::serialize_node(node)),
        _ => write_markup(&[Item::Node(node.clone())], writer, budget),
    }
}

/// Whether the normalized sequence is a well-formed document entity: one
/// element and no text at the top level (SEPM0004).
fn is_document_entity(items: &[Item]) -> bool {
    let mut elements = 0;
    for item in items {
        let Item::Node(node) = item else { return false };
        let top: Vec<Node> =
            if node.kind() == NodeKind::Document { node.children().collect() } else { vec![node.clone()] };
        for n in top {
            match n.kind() {
                NodeKind::Element => elements += 1,
                NodeKind::Text => return false,
                _ => {}
            }
        }
    }
    elements == 1
}

/// The boolean attributes of HTML 4.01 and HTML5, which are minimized when
/// the value equals the name (§7.2).
const HTML_BOOLEAN: [&str; 30] = [
    "allowfullscreen",
    "async",
    "autofocus",
    "autoplay",
    "checked",
    "compact",
    "controls",
    "declare",
    "default",
    "defer",
    "disabled",
    "formnovalidate",
    "hidden",
    "ismap",
    "itemscope",
    "loop",
    "multiple",
    "muted",
    "nohref",
    "noresize",
    "noshade",
    "novalidate",
    "nowrap",
    "open",
    "readonly",
    "required",
    "reversed",
    "scoped",
    "seamless",
    "selected",
];

/// Phrasing (inline) elements: whitespace must not be added next to them
/// (§7.4.3).
const HTML_INLINE: [&str; 55] = [
    "a", "abbr", "acronym", "applet", "audio", "b", "basefont", "bdi", "bdo", "big", "br", "button", "canvas", "cite",
    "code", "data", "datalist", "del", "dfn", "em", "embed", "font", "i", "iframe", "img", "input", "ins", "kbd",
    "keygen", "label", "map", "mark", "math", "meter", "noscript", "object", "output", "progress", "q", "ruby", "s",
    "samp", "select", "small", "span", "strike", "strong", "sub", "sup", "svg", "textarea", "time", "tt", "u", "var",
];

/// Whether the attribute holds a URI (Serialization 3.1 Appendix D); both
/// names in lower case.
fn is_uri_attribute(element: &str, attribute: &str) -> bool {
    let elements: &[&str] = match attribute {
        "action" => &["form"],
        "archive" | "classid" | "data" => &["object"],
        "background" => &["body"],
        "cite" => &["blockquote", "del", "ins", "q"],
        "codebase" => &["applet", "object"],
        "datasrc" => &["button", "div", "input", "object", "select", "span", "table", "textarea"],
        "for" => &["script"],
        "formaction" => &["button", "input"],
        "href" => &["a", "area", "base", "link"],
        "icon" => &["command"],
        "longdesc" => &["frame", "iframe", "img"],
        "manifest" => &["html"],
        "name" => &["a"],
        "poster" => &["video"],
        "profile" => &["head"],
        "src" => &["audio", "embed", "frame", "iframe", "img", "input", "script", "source", "track", "video"],
        "usemap" => &["img", "input", "object"],
        _ => return false,
    };
    elements.contains(&element)
}

/// Percent-encodes everything outside printable ASCII, like
/// `fn:escape-html-uri`.
fn escape_uri(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if (' '..='~').contains(&c) {
            out.push(c);
        } else {
            let mut buffer = [0u8; 4];
            for b in c.encode_utf8(&mut buffer).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// Whether a character must be written as a character reference in markup:
/// controls, NEL and LINE SEPARATOR (§5), or not representable.
fn needs_reference(c: char, max_char: u32) -> bool {
    let cp = u32::from(c);
    matches!(cp, 0x7F..=0x9F | 0x2028) || cp > max_char || (cp < 0x20 && !matches!(cp, 0x9 | 0xA | 0xD))
}

/// Elements that are always empty in every version of HTML, then those that
/// are only before HTML 5, and only in it (§6, §7.1).
const HTML_VOID: [&str; 11] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param"];
const HTML_4_VOID: [&str; 3] = ["basefont", "frame", "isindex"];
const HTML_5_VOID: [&str; 4] = ["keygen", "source", "track", "wbr"];

enum Step {
    /// A node, its depth and whether whitespace is significant around it
    /// (`xml:space="preserve"` or `suppress-indentation` on an ancestor).
    Visit(Node, usize, bool),
    Close(String, usize, bool),
    Newline(usize),
}

struct Writer<'a> {
    params: Cow<'a, OutputParams>,
    max_char: u32,
    /// Whether names and comments with characters that the encoding lacks
    /// are written with references, although these mean nothing there.
    lenient: bool,
    doctype_written: bool,
    /// The depth of the open `script` or `style` element of HTML: nothing in
    /// it is escaped (§7.2).
    raw_from: Option<usize>,
    cdata: HashSet<(Option<String>, String)>,
    suppress: HashSet<(Option<String>, String)>,
    /// The namespaces that prefixes were bound to on the open elements, and
    /// the prefixes with the depth of these. Only used where elements are
    /// written without their prefixes.
    bindings: HashMap<Option<String>, Vec<String>>,
    written: Vec<(usize, Option<String>)>,
    /// Text that is still to be normalized together with what follows it.
    /// Only used for that: adjacent items make up one text node (§2).
    pending: String,
}

/// The namespaces whose elements have no prefix in HTML 5 (§6, §7.1).
fn is_unprefixed_namespace(uri: &str) -> bool {
    matches!(uri, namespaces::XHTML | namespaces::SVG | namespaces::MATHML)
}

fn is_xhtml(name: &QName) -> bool {
    name.namespace() == Some(namespaces::XHTML)
}

/// Whether a child of `head` is `<meta http-equiv="Content-Type">`.
fn is_content_type_meta(node: &Node) -> bool {
    node.kind() == NodeKind::Element
        && node.name().is_some_and(|n| n.local_name().eq_ignore_ascii_case("meta"))
        && node.attributes().any(|a| {
            a.name().is_some_and(|n| n.local_name().eq_ignore_ascii_case("http-equiv"))
                && a.string_value().trim().eq_ignore_ascii_case("content-type")
        })
}

fn key(q: &QName) -> (Option<String>, String) {
    (q.namespace().map(str::to_owned), q.local_name().to_owned())
}

impl<'a> Writer<'a> {
    fn new(params: &'a OutputParams) -> Self {
        Self::of(Cow::Borrowed(params))
    }

    fn of(params: Cow<'a, OutputParams>) -> Self {
        Writer {
            max_char: params.max_char().unwrap_or(0x10FFFF),
            lenient: false,
            doctype_written: false,
            raw_from: None,
            cdata: params.cdata_section_elements.iter().map(key).collect(),
            suppress: params.suppress_indentation.iter().map(key).collect(),
            bindings: HashMap::new(),
            written: Vec::new(),
            pending: String::new(),
            params,
        }
    }

    fn html_like(&self) -> bool {
        matches!(self.params.method, Method::Html | Method::Xhtml)
    }

    /// Whether prefixes of elements are dropped: prefix normalization of the
    /// xhtml method (§6), and the same rule of the html method (§7.1).
    fn drops_prefixes(&self) -> bool {
        self.html_like() && self.params.is_html5()
    }

    /// The name of an element as it is written.
    fn element_name(&self, node: &Node) -> String {
        let Some(name) = node.name() else { return String::new() };
        if self.drops_prefixes() && name.namespace().is_some_and(is_unprefixed_namespace) {
            return name.local_name().to_owned();
        }
        name.lexical()
    }

    /// The namespace declarations to write for an element.
    fn declarations(&mut self, node: &Node, depth: usize) -> Vec<(Option<String>, String)> {
        let own: Vec<(Option<String>, String)> = if depth == 0 {
            node.in_scope_namespaces().into_iter().filter(|(p, _)| p.as_deref() != Some("xml")).collect()
        } else {
            // Prefixes are only undeclared on request (§5.1.8).
            let undeclare = self.params.undeclare_prefixes && self.is_xml();
            let written = |(p, u): &(Option<&str>, &str)| undeclare || p.is_none() || !u.is_empty();
            let declarations = node.namespace_declarations().into_iter().filter(written);
            declarations.map(|(p, u)| (p.map(str::to_owned), u.to_owned())).collect()
        };
        if !self.drops_prefixes() {
            return own;
        }
        while self.written.last().is_some_and(|(d, _)| *d >= depth) {
            if let Some((_, prefix)) = self.written.pop() {
                self.bindings.entry(prefix).and_modify(|uris| drop(uris.pop()));
            }
        }
        // What the names need comes first: an unprefixed element has the
        // default namespace.
        let mut wanted: Vec<(Option<String>, String)> = Vec::new();
        if let Some(name) = node.name() {
            let uri = name.namespace().unwrap_or_default();
            if name.prefix().is_none() || is_unprefixed_namespace(uri) {
                wanted.push((None, uri.to_owned()));
            }
        }
        for attribute in node.attributes() {
            if let Some((prefix, uri)) = attribute.name().and_then(|n| Some((n.prefix()?, n.namespace()?))) {
                if prefix != "xml" && is_unprefixed_namespace(uri) {
                    wanted.push((Some(prefix.to_owned()), uri.to_owned()));
                }
            }
        }
        // Other declarations of the three namespaces are dropped.
        wanted.extend(own.into_iter().filter(|(_, uri)| !is_unprefixed_namespace(uri)));
        let mut decided: HashSet<Option<String>> = HashSet::new();
        wanted.retain(|(prefix, uri)| {
            // For each prefix, the first one counts.
            if !decided.insert(prefix.clone()) {
                return false;
            }
            let uris = self.bindings.entry(prefix.clone()).or_default();
            if uris.last().map_or("", String::as_str) == uri {
                return false;
            }
            uris.push(uri.clone());
            self.written.push((depth, prefix.clone()));
            true
        });
        wanted
    }

    /// Whether an HTML element never has content. The html method also counts
    /// those of earlier versions in HTML 5.
    fn is_void(&self, local: &str) -> bool {
        let html5 = self.params.is_html5();
        HTML_VOID.contains(&local)
            || (html5 && HTML_5_VOID.contains(&local))
            || ((!html5 || self.params.method == Method::Html) && HTML_4_VOID.contains(&local))
    }

    /// Whether `node` is an HTML element for the html/xhtml methods: in no
    /// namespace (html) or in the XHTML namespace (xhtml, and html from
    /// version 5.0 on).
    fn is_html_element(&self, node: &Node) -> bool {
        let ns = node.name().and_then(|n| n.namespace().map(str::to_owned));
        match self.params.method {
            Method::Html => ns.is_none() || (ns.as_deref() == Some(namespaces::XHTML) && self.params.is_html5()),
            // At version 5.0 a name in no namespace also qualifies (§6).
            Method::Xhtml => ns.as_deref() == Some(namespaces::XHTML) || (ns.is_none() && self.params.is_html5()),
            _ => false,
        }
    }

    /// Whether the output is XML, so that its version counts.
    fn is_xml(&self) -> bool {
        matches!(self.params.method, Method::Xml | Method::Xhtml)
    }

    /// Checks a character that would be written as a reference, or as it is if
    /// it is `literal` (§5, §7.3).
    fn check_allowed(&self, c: char, literal: bool) -> Result<()> {
        let version_1_0 = self.params.version.as_deref().is_none_or(|v| v.trim() == "1.0");
        let (code, allowed) = if self.is_xml() {
            let allowed = if version_1_0 { is_xml_char(c) } else { !literal || !is_xml11_restricted_char(c) };
            ("SERE0006", allowed)
        } else {
            let control = is_xml11_restricted_char(c) || c == '\u{85}';
            ("SERE0014", !control || self.params.method != Method::Html || self.params.is_html5())
        };
        if allowed {
            return Ok(());
        }
        Err(Error::new(code, format!("U+{:04X} cannot be written by this output method and version", u32::from(c))))
    }

    fn text(&mut self, s: &str, out: &mut String) -> Result<()> {
        if self.params.normalization.is_none() {
            return self.expanded_text(s, out);
        }
        self.pending.push_str(s);
        check_length(&self.pending, &self.params)
    }

    /// Writes the pending text, before markup or at the end.
    fn flush(&mut self, out: &mut String) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.pending);
        self.expanded_text(&text, out)
    }

    fn expanded_text(&self, s: &str, out: &mut String) -> Result<()> {
        for run in self.params.text_runs(s)? {
            match run {
                Run::Mapped(s) => out.push_str(s),
                Run::Text(s) if self.params.method == Method::Text => out.push_str(&s),
                Run::Text(s) => self.escaped_text(&s, out)?,
            }
        }
        Ok(())
    }

    fn escaped_text(&self, s: &str, out: &mut String) -> Result<()> {
        for c in s.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '\r' => out.push_str("&#xD;"),
                c if needs_reference(c, self.max_char) => {
                    self.check_allowed(c, false)?;
                    out.push_str(&format!("&#x{:X};", u32::from(c)));
                }
                c => out.push(c),
            }
        }
        Ok(())
    }

    /// Text of which XSLT demands that it is not escaped (XSLT 3.0 §26.2).
    /// Character maps and CDATA sections are not for it either, only
    /// characters that the encoding lacks still become references.
    fn unescaped_text(&self, s: &str, out: &mut String) -> Result<()> {
        for c in s.chars() {
            if u32::from(c) > self.max_char {
                out.push_str(&format!("&#x{:X};", u32::from(c)));
            } else {
                self.check_allowed(c, true)?;
                out.push(c);
            }
        }
        Ok(())
    }

    /// Text that allows no character references (script, style).
    fn raw_text(&self, s: &str, out: &mut String) -> Result<()> {
        for run in self.params.text_runs(s)? {
            match run {
                Run::Mapped(s) => out.push_str(s),
                Run::Text(s) => self.literal(&s, out)?,
            }
        }
        Ok(())
    }

    /// `SERE0008` for a character the encoding cannot represent where no
    /// character reference is allowed (§5.1.3).
    fn check_encodable(&self, c: char) -> Result<()> {
        if u32::from(c) > self.max_char {
            return Err(Error::new(
                "SERE0008",
                format!("U+{:04X} cannot be represented in {} here", u32::from(c), self.params.encoding),
            ));
        }
        Ok(())
    }

    /// Copies names, comments and processing instructions.
    fn literal(&self, s: &str, out: &mut String) -> Result<()> {
        // The adaptive method is for people: it shows what it can.
        if self.lenient && s.chars().any(|c| u32::from(c) > self.max_char) {
            for c in s.chars() {
                match u32::from(c) {
                    code if code > self.max_char => out.push_str(&format!("&#x{code:X};")),
                    _ => out.push(c),
                }
            }
            return Ok(());
        }
        for c in s.chars() {
            self.check_encodable(c)?;
            self.check_allowed(c, true)?;
        }
        out.push_str(s);
        Ok(())
    }

    /// Writes the name of an element, attribute or processing instruction.
    fn name(&self, name: &str, out: &mut String) -> Result<()> {
        self.params.check_start(name)?;
        self.literal(name, out)
    }

    /// A text node as CDATA sections; characters the encoding lacks are
    /// written as references between sections (§5.1.5).
    fn cdata_text(&self, s: &str, out: &mut String) -> Result<()> {
        let s = &*self.params.normalized(s);
        self.params.check_start(s)?;
        let mut open = false;
        let mut brackets = 0;
        for (i, c) in s.char_indices() {
            if needs_reference(c, self.max_char) {
                self.check_allowed(c, false)?;
                if open {
                    out.push_str("]]>");
                    open = false;
                }
                out.push_str(&format!("&#x{:X};", u32::from(c)));
                brackets = 0;
                continue;
            }
            if open && brackets >= 2 && c == '>' {
                out.push_str("]]>");
                open = false;
            }
            if !open {
                // A section after a reference is a text of its own.
                self.params.check_start(s.get(i..).unwrap_or_default())?;
                out.push_str("<![CDATA[");
                open = true;
            }
            brackets = if c == ']' { brackets + 1 } else { 0 };
            out.push(c);
        }
        if open {
            out.push_str("]]>");
        }
        Ok(())
    }

    fn attribute_value(&self, s: &str, out: &mut String) -> Result<()> {
        for run in self.params.runs(s) {
            match run {
                Run::Mapped(s) => out.push_str(s),
                Run::Text(s) => self.escaped_value(&s, out)?,
            }
        }
        Ok(())
    }

    /// Escapes the value of an attribute, or of what is none in the data
    /// model and so has no character mapping and no normalization.
    fn escaped_value(&self, s: &str, out: &mut String) -> Result<()> {
        let html = self.params.method == Method::Html;
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '&' if html && chars.peek() == Some(&'{') => out.push('&'),
                '&' => out.push_str("&amp;"),
                '<' if html => out.push('<'),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\t' => out.push_str("&#x9;"),
                '\n' => out.push_str("&#xA;"),
                '\r' => out.push_str("&#xD;"),
                c if needs_reference(c, self.max_char) => {
                    self.check_allowed(c, false)?;
                    out.push_str(&format!("&#x{:X};", u32::from(c)));
                }
                c => out.push(c),
            }
        }
        Ok(())
    }

    fn newline(&self, depth: usize, out: &mut String) {
        out.push('\n');
        for _ in 0..depth {
            out.push_str("  ");
        }
    }

    fn doctype(&mut self, node: &Node, out: &mut String) {
        if self.doctype_written {
            return;
        }
        self.doctype_written = true;
        let name = self.element_name(node);
        // Text before the first element may only be whitespace (§6.1.7,
        // §7.4.6).
        let html5 = self.html_like()
            && self.params.is_html5()
            && self.is_html_element(node)
            && node
                .axis(pegnix_xdm::node::Axis::PrecedingSibling)
                .all(|n| n.kind() != NodeKind::Text || n.string_value().trim().is_empty());
        let quote = |system: &str| if system.contains('"') { '\'' } else { '"' };
        match (&self.params.doctype_public, &self.params.doctype_system) {
            (Some(public), Some(system)) => {
                let q = quote(system);
                out.push_str(&format!("<!DOCTYPE {name} PUBLIC \"{public}\" {q}{system}{q}>"));
            }
            (None, Some(system)) => {
                let q = quote(system);
                out.push_str(&format!("<!DOCTYPE {name} SYSTEM {q}{system}{q}>"));
            }
            (Some(public), None) if self.params.method == Method::Html => {
                out.push_str(&format!("<!DOCTYPE {name} PUBLIC \"{public}\">"));
            }
            _ if html5 && name.eq_ignore_ascii_case("html") => out.push_str(&format!("<!DOCTYPE {name}>")),
            _ => return,
        }
        if self.params.indent {
            out.push('\n');
        }
    }

    /// Names of HTML are the same in upper and lower case (§7.4.3).
    fn suppresses_indentation(&self, node: &Node) -> bool {
        let Some(name) = node.name().filter(|_| !self.suppress.is_empty()) else { return false };
        if self.suppress.contains(&key(name)) {
            return true;
        }
        let known = self.is_html_element(node) || name.namespace().is_some_and(is_unprefixed_namespace);
        self.params.method == Method::Html
            && known
            && self.suppress.iter().any(|(namespace, local)| {
                namespace.as_deref() == name.namespace() && local.eq_ignore_ascii_case(name.local_name())
            })
    }

    /// Whether an element's children may be indented: no non-whitespace
    /// text, and not listed in suppress-indentation.
    fn indentable(&self, node: &Node, children: &[Node]) -> bool {
        if !self.params.indent || self.suppresses_indentation(node) {
            return false;
        }
        if self.html_like() {
            let inline = |n: &Node| match n.kind() {
                NodeKind::Element => {
                    n.name().is_some_and(|q| HTML_INLINE.contains(&q.local_name().to_ascii_lowercase().as_str()))
                }
                kind => kind == NodeKind::ProcessingInstruction,
            };
            let formatted = node.name().is_some_and(|n| {
                matches!(
                    n.local_name().to_ascii_lowercase().as_str(),
                    "pre" | "script" | "style" | "title" | "textarea"
                )
            });
            if formatted || children.iter().any(inline) {
                return false;
            }
        }
        children.iter().all(|c| c.kind() != NodeKind::Text || c.string_value().trim().is_empty())
    }

    /// Writes a part of a document for the methods `xml` and `text`, without
    /// indentation.
    fn part(&mut self, part: &TreePart, budget: &WorkBudget, out: &mut String) -> Result<()> {
        /// What is left to do: a node with its depth, and whether it started
        /// before and goes on later; or the end of an element.
        enum Left {
            Node(Node, usize, bool, bool),
            End(Node),
        }
        let is_text = self.params.method == Method::Text;
        let mut stack = vec![Left::Node(part.root.clone(), 0, true, true)];
        while let Some(left) = stack.pop() {
            let (node, depth, started, open) = match left {
                Left::Node(node, depth, started, open) => (node, depth, started, open),
                Left::End(node) => {
                    self.flush(out)?;
                    out.push_str("</");
                    out.push_str(&self.element_name(&node));
                    out.push('>');
                    continue;
                }
            };
            budget.spend(1)?;
            let is_whole = !started && !open;
            if is_whole {
                // The document has the depth 0, its children as well.
                self.node_at(&node, depth - 1, budget, out)?;
                continue;
            }
            let children: Vec<Node> = node.children().collect();
            if node.kind() == NodeKind::Element && !is_text {
                if !started {
                    if children.is_empty() {
                        continue;
                    }
                    self.flush(out)?;
                    self.start_tag(&node, depth - 1, out)?;
                    out.push('>');
                }
                if !open {
                    stack.push(Left::End(node));
                }
            }
            let count = children.len();
            for (i, child) in children.into_iter().enumerate().rev() {
                let started = started && i == 0 && depth < part.started;
                let open = open && i + 1 == count && depth < part.open;
                stack.push(Left::Node(child, depth + 1, started, open));
            }
        }
        Ok(())
    }

    fn node(&mut self, root: &Node, budget: &WorkBudget, out: &mut String) -> Result<()> {
        self.node_at(root, 0, budget, out)
    }

    fn node_at(&mut self, root: &Node, depth: usize, budget: &WorkBudget, out: &mut String) -> Result<()> {
        let mut stack = vec![Step::Visit(root.clone(), depth, false)];
        while let Some(step) = stack.pop() {
            check_length(out, &self.params)?;
            budget.spend(1)?;
            // Documents are only their children here, and the text method
            // makes one text of everything (§4).
            let is_text =
                matches!(&step, Step::Visit(n, ..) if matches!(n.kind(), NodeKind::Text | NodeKind::Document));
            if !is_text && self.params.method != Method::Text {
                self.flush(out)?;
            }
            let (node, depth, preserve) = match step {
                Step::Close(name, depth, indented) => {
                    if self.raw_from == Some(depth) {
                        self.raw_from = None;
                    }
                    if indented {
                        self.newline(depth, out);
                    }
                    out.push_str("</");
                    out.push_str(&name);
                    out.push('>');
                    continue;
                }
                Step::Newline(depth) => {
                    self.newline(depth, out);
                    continue;
                }
                Step::Visit(n, d, p) => (n, d, p),
            };
            match node.kind() {
                NodeKind::Document => {
                    let children: Vec<Node> = node.children().collect();
                    let indent = self.params.indent && self.params.method != Method::Text;
                    for (i, c) in children.into_iter().enumerate().rev() {
                        let newline = indent && i > 0 && c.kind() != NodeKind::Text;
                        stack.push(Step::Visit(c, depth, preserve));
                        if newline {
                            stack.push(Step::Newline(0));
                        }
                    }
                }
                NodeKind::Element => self.element(&node, depth, preserve, &mut stack, out)?,
                NodeKind::Text => {
                    let parent_name = node.parent().and_then(|p| p.name().cloned());
                    let cdata = parent_name.as_ref().is_some_and(|n| self.cdata.contains(&key(n)));
                    let text = node.string_value();
                    // cdata-section-elements applies to HTML only in XML
                    // islands, i.e. outside HTML elements (§7.4.4).
                    let in_html =
                        self.params.method == Method::Html && node.parent().is_some_and(|p| self.is_html_element(&p));
                    let write = |writer: &mut Self, text: &str, out: &mut String| {
                        if cdata && writer.params.method != Method::Text && !in_html {
                            writer.cdata_text(text, out)
                        } else if writer.raw_from.is_some() {
                            writer.raw_text(text, out)
                        } else {
                            writer.text(text, out)
                        }
                    };
                    let unescaped = if self.params.method == Method::Text { &[] } else { node.unescaped_parts() };
                    let mut end = 0;
                    for part in unescaped {
                        write(self, text.get(end..part.start).unwrap_or_default(), out)?;
                        self.flush(out)?;
                        self.unescaped_text(text.get(part.clone()).unwrap_or_default(), out)?;
                        end = part.end;
                    }
                    write(self, text.get(end..).unwrap_or_default(), out)?;
                }
                NodeKind::Comment if self.params.method != Method::Text => {
                    out.push_str("<!--");
                    self.literal(&node.string_value(), out)?;
                    out.push_str("-->");
                }
                NodeKind::ProcessingInstruction if self.params.method != Method::Text => {
                    out.push_str("<?");
                    self.name(node.name().map(|n| n.local_name()).unwrap_or(""), out)?;
                    let data = node.string_value();
                    if self.params.method == Method::Html && data.contains('>') {
                        return Err(Error::new(
                            "SERE0015",
                            "'>' in a processing instruction cannot be written as HTML",
                        ));
                    }
                    if !data.is_empty() {
                        out.push(' ');
                        self.literal(&data, out)?;
                    }
                    out.push_str(if self.params.method == Method::Html { ">" } else { "?>" });
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn attributes(&self, node: &Node, html: bool, element: &str, out: &mut String) -> Result<()> {
        for attribute in node.attributes() {
            out.push(' ');
            let name = attribute.name().map(|n| n.lexical()).unwrap_or_default();
            self.name(&name, out)?;
            let value = attribute.string_value();
            let lower = name.to_ascii_lowercase();
            if html
                && self.params.method == Method::Html
                && HTML_BOOLEAN.contains(&lower.as_str())
                && value.eq_ignore_ascii_case(&name)
            {
                continue;
            }
            out.push_str("=\"");
            if self.raw_from.is_some() {
                self.raw_text(&value, out)?;
            } else if html && self.params.escape_uri_attributes && is_uri_attribute(element, &lower) {
                let value = self.params.normalize_nfc.map_or_else(|| value.clone(), |f| f(&value));
                // URI escaping takes the place of mapping and normalization.
                self.escaped_value(&escape_uri(&value), out)?;
            } else {
                self.attribute_value(&value, out)?;
            }
            out.push('"');
        }
        Ok(())
    }

    /// Writes the start tag of an element up to its attributes.
    fn start_tag(&mut self, node: &Node, depth: usize, out: &mut String) -> Result<()> {
        let name = self.element_name(node);
        out.push('<');
        self.name(&name, out)?;
        for (prefix, uri) in self.declarations(node, depth) {
            match prefix {
                Some(p) => {
                    out.push_str(" xmlns:");
                    out.push_str(&p);
                }
                None => out.push_str(" xmlns"),
            }
            out.push_str("=\"");
            self.escaped_value(&uri, out)?;
            out.push('"');
        }
        let html = self.is_html_element(node);
        let local = node.name().map(|n| n.local_name().to_ascii_lowercase()).unwrap_or_default();
        self.attributes(node, html, &local, out)
    }

    fn element(
        &mut self,
        node: &Node,
        depth: usize,
        preserve: bool,
        stack: &mut Vec<Step>,
        out: &mut String,
    ) -> Result<()> {
        if self.params.method == Method::Text {
            let children: Vec<Node> = node.children().collect();
            stack.extend(children.into_iter().rev().map(|c| Step::Visit(c, depth + 1, preserve)));
            return Ok(());
        }
        if depth == 0 || node.parent().is_none_or(|p| p.kind() == NodeKind::Document) {
            self.doctype(node, out);
        }
        self.start_tag(node, depth, out)?;
        let name = self.element_name(node);
        let html = self.is_html_element(node);
        let local = node.name().map(|n| n.local_name().to_ascii_lowercase()).unwrap_or_default();
        let mut children: Vec<Node> = node.children().collect();
        // Before HTML 5, elements of XHTML are unknown ones for the html method
        // (§7.1), but the rule for the head speaks of every `head` (§7.4.13).
        let foreign = !html && self.params.method == Method::Html && node.name().is_some_and(is_xhtml);
        let meta = self.params.include_content_type && (html || foreign) && local == "head";
        if meta {
            // The generated meta element replaces existing ones (§7.4.13).
            children.retain(|c| !is_content_type_meta(c));
        }
        let preserve = match node.attribute(Some(namespaces::XML), "space").map(|a| a.string_value()).as_deref() {
            Some("preserve") => true,
            Some("default") => false,
            _ => preserve,
        } || self.suppresses_indentation(node);
        if children.is_empty() && !meta {
            if html && self.is_void(&local) {
                out.push_str(if self.params.method == Method::Html { ">" } else { " />" });
            } else if html || (self.params.method == Method::Xhtml) {
                out.push_str("></");
                out.push_str(&name);
                out.push('>');
            } else {
                out.push_str("/>");
            }
            return Ok(());
        }
        out.push('>');
        if self.raw_from.is_none()
            && html
            && self.params.method == Method::Html
            && matches!(local.as_str(), "script" | "style")
        {
            self.raw_from = Some(depth);
        }
        let indented = !preserve && self.indentable(node, &children);
        if indented {
            children.retain(|c| c.kind() != NodeKind::Text);
        }
        if meta {
            if indented {
                self.newline(depth + 1, out);
            }
            // In the namespace (and with the prefix) of the head element.
            let prefix = name.split_once(':').map(|(p, _)| format!("{p}:")).unwrap_or_default();
            out.push_str(&format!("<{prefix}meta http-equiv=\"Content-Type\" content=\""));
            let media = self.params.media_type.as_deref().unwrap_or("text/html");
            self.attribute_value(&format!("{media}; charset={}", self.params.encoding), out)?;
            out.push_str(match self.params.method {
                Method::Html => "\">",
                _ => "\" />",
            });
            if foreign {
                out.push_str(&format!("</{prefix}meta>"));
            }
        }
        stack.push(Step::Close(name, depth, indented && !children.is_empty()));
        for c in children.into_iter().rev() {
            stack.push(Step::Visit(c, depth + 1, preserve));
            if indented {
                stack.push(Step::Newline(depth + 1));
            }
        }
        Ok(())
    }
}

/// Writes a JSON string literal.
fn json_string(s: &str, params: &OutputParams, out: &mut String) -> Result<()> {
    let max_char = params.max_char()?;
    out.push('"');
    for run in params.text_runs(s)? {
        match run {
            Run::Mapped(s) => out.push_str(s),
            Run::Text(s) => json_escaped(&s, max_char, out),
        }
    }
    out.push('"');
    Ok(())
}

fn json_escaped(s: &str, max_char: u32, out: &mut String) {
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' => out.push_str("\\/"),
            '\u{8}' => out.push_str("\\b"),
            '\u{C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if matches!(u32::from(c), 0..=0x1F | 0x7F..=0x9F) => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            // Characters the encoding cannot represent: UTF-16 escapes.
            c if u32::from(c) > max_char => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04X}"));
                }
            }
            c => out.push(c),
        }
    }
}

enum JsonTask<'a> {
    Value(&'a Item),
    Sequence(&'a pegnix_xdm::Sequence),
    Text(&'static str),
    Key(String),
}

fn json_atomic(a: &AtomicValue, params: &OutputParams, out: &mut String) -> Result<()> {
    match a.plain() {
        AtomicValue::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
        a if a.is_numeric() => {
            if a.to_f64().is_some_and(|f| !f.is_finite()) {
                return Err(Error::new("SERE0020", "NaN and infinity cannot be serialized as JSON"));
            }
            out.push_str(&a.string_value());
        }
        a => json_string(&a.string_value(), params, out)?,
    }
    Ok(())
}

fn json_value(root: &Item, params: &OutputParams, budget: &WorkBudget, out: &mut String) -> Result<()> {
    let mut tasks = vec![JsonTask::Value(root)];
    while let Some(task) = tasks.pop() {
        check_length(out, params)?;
        budget.spend(1)?;
        let item = match task {
            JsonTask::Text(t) => {
                out.push_str(t);
                continue;
            }
            JsonTask::Key(k) => {
                out.push_str(&k);
                continue;
            }
            JsonTask::Sequence(seq) => match seq.as_slice() {
                [] => {
                    out.push_str("null");
                    continue;
                }
                [item] => item,
                _ => {
                    return Err(Error::new(
                        "SERE0023",
                        "a sequence of more than one item cannot be serialized as JSON",
                    ));
                }
            },
            JsonTask::Value(item) => item,
        };
        match item {
            Item::Atomic(a) => json_atomic(a, params, out)?,
            Item::Node(n) => {
                // Only the method is passed on; other parameters keep
                // their defaults (§9.1.15).
                let node_params = OutputParams {
                    method: params.json_node_output_method,
                    max_length: params.max_length,
                    normalize_nfc: params.normalize_nfc,
                    default_html_version: params.default_html_version.clone(),
                    ..OutputParams::default()
                };
                let text = markup(&[Item::Node(n.clone())], &node_params, budget)?;
                json_string(&text, params, out)?;
            }
            Item::Array(a) => {
                out.push('[');
                tasks.push(JsonTask::Text("]"));
                for (i, m) in a.members().iter().enumerate().rev() {
                    tasks.push(JsonTask::Sequence(m));
                    if i > 0 {
                        tasks.push(JsonTask::Text(","));
                    }
                }
            }
            Item::Map(m) => {
                out.push('{');
                tasks.push(JsonTask::Text("}"));
                let entries: Vec<_> = m.entries().collect();
                let mut seen = HashSet::new();
                let mut pending = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    let name = k.string_value();
                    if !seen.insert(name.clone()) && !params.allow_duplicate_names {
                        return Err(Error::new("SERE0022", format!("duplicate key '{name}' in JSON output")));
                    }
                    let mut rendered = String::new();
                    json_string(&name, params, &mut rendered)?;
                    rendered.push(':');
                    pending.push((rendered, v));
                }
                for (i, (k, v)) in pending.into_iter().enumerate().rev() {
                    tasks.push(JsonTask::Sequence(v));
                    tasks.push(JsonTask::Key(k));
                    if i > 0 {
                        tasks.push(JsonTask::Text(","));
                    }
                }
            }
            Item::Function(_) => return Err(Error::new("SERE0021", "a function item cannot be serialized as JSON")),
        }
    }
    Ok(())
}

/// Pretty-prints compact JSON text (two spaces per level); fails with
/// `XPDY0130` when the result would exceed `max_length` bytes.
pub fn indent_json(json: &str, max_length: usize) -> Result<String> {
    let mut out = String::with_capacity(json.len() * 2);
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut chars = json.chars().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                if matches!(chars.peek(), Some('}' | ']')) {
                    if let Some(close) = chars.next() {
                        out.push(close);
                    }
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c => out.push(c),
        }
        if out.len() > max_length {
            return Err(Error::dynamic_limit(format!("indented JSON exceeds the limit of {max_length} bytes")));
        }
    }
    Ok(out)
}
