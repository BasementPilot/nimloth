//! Serialization of XDM sequences (XSLT and XQuery Serialization 3.1):
//! the `xml`, `xhtml`, `html`, `text`, `json` and `adaptive` output
//! methods with the parameters that apply to string output.
//!
//! Every traversal uses an explicit work list, so arbitrarily deep trees
//! and nested maps or arrays cannot overflow the call stack.

use std::collections::{HashMap, HashSet};

use pegnix_xdm::chars::{is_xml_char, is_xml11_restricted_char};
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
        }
    }
}

impl OutputParams {
    /// Whether the requested HTML version is 5.0: `html-version`, else 5. For
    /// the html method `version` comes before the default (§7.4.1); for
    /// xhtml it is the version of XML.
    fn is_html5(&self) -> bool {
        let version = self.version.as_deref().filter(|_| self.method == Method::Html);
        let requested = self.html_version.as_deref().or(version);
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
                let requested = self.html_version.as_deref().or(self.version.as_deref()).unwrap_or("5").trim();
                if !requested.parse::<f64>().is_ok_and(|v| (1.0..=5.0).contains(&v)) {
                    return Err(Error::new("SESU0013", format!("unsupported HTML version {requested}")));
                }
            }
            _ => {}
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
                crate::serialize::adaptive(item, &mut out, params.max_length, budget)?;
            }
            Ok(out)
        }
        _ => markup(items, params, budget),
    }
}

/// Sequence normalization (Serialization 3.1 §2) followed by markup or
/// text output.
fn markup(items: &[Item], params: &OutputParams, budget: &WorkBudget) -> Result<String> {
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
    let mut writer = Writer::new(params);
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
    let mut previous_atomic = false;
    for (i, item) in flat.iter().enumerate() {
        check_length(&out, params)?;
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
    Ok(out)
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
const HTML_BOOLEAN: [&str; 27] = [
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
        "value" => &["input"],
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
    params: &'a OutputParams,
    max_char: u32,
    doctype_written: bool,
    cdata: HashSet<(Option<String>, String)>,
    suppress: HashSet<(Option<String>, String)>,
    /// The namespaces that prefixes were bound to on the open elements, and
    /// the prefixes with the depth of these. Only used where elements are
    /// written without their prefixes.
    bindings: HashMap<Option<String>, Vec<String>>,
    written: Vec<(usize, Option<String>)>,
}

/// The namespaces whose elements have no prefix in HTML 5 (§6, §7.1).
fn is_unprefixed_namespace(uri: &str) -> bool {
    matches!(uri, namespaces::XHTML | namespaces::SVG | namespaces::MATHML)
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
        Writer {
            params,
            max_char: params.max_char().unwrap_or(0x10FFFF),
            doctype_written: false,
            cdata: params.cdata_section_elements.iter().map(key).collect(),
            suppress: params.suppress_indentation.iter().map(key).collect(),
            bindings: HashMap::new(),
            written: Vec::new(),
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

    fn mapped(&self, c: char, out: &mut String) -> bool {
        match self.params.character_map.get(&c) {
            Some(s) => {
                out.push_str(s);
                true
            }
            None => false,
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

    fn text(&self, s: &str, out: &mut String) -> Result<()> {
        if self.params.method == Method::Text {
            for c in s.chars() {
                if !self.mapped(c, out) {
                    out.push(c);
                }
            }
            return Ok(());
        }
        for c in s.chars() {
            if self.mapped(c, out) {
                continue;
            }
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

    /// Text that allows no character references (script, style).
    fn raw_text(&self, s: &str, out: &mut String) -> Result<()> {
        for c in s.chars() {
            if !self.mapped(c, out) {
                self.check_encodable(c)?;
                self.check_allowed(c, true)?;
                out.push(c);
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
        for c in s.chars() {
            self.check_encodable(c)?;
            self.check_allowed(c, true)?;
        }
        out.push_str(s);
        Ok(())
    }

    /// A text node as CDATA sections; characters the encoding lacks are
    /// written as references between sections (§5.1.5).
    fn cdata_text(&self, s: &str, out: &mut String) -> Result<()> {
        let mut open = false;
        let mut brackets = 0;
        for c in s.chars() {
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
        let html = self.params.method == Method::Html;
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if self.mapped(c, out) {
                continue;
            }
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
        // Only whitespace may precede the first element (§6.1.7, §7.4.6).
        let html5 = self.html_like()
            && self.params.is_html5()
            && node
                .axis(pegnix_xdm::node::Axis::PrecedingSibling)
                .all(|n| n.kind() == NodeKind::Text && n.string_value().trim().is_empty());
        match (&self.params.doctype_public, &self.params.doctype_system) {
            (Some(public), Some(system)) => {
                out.push_str(&format!("<!DOCTYPE {name} PUBLIC \"{public}\" \"{system}\">"));
            }
            (None, Some(system)) => out.push_str(&format!("<!DOCTYPE {name} SYSTEM \"{system}\">")),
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

    /// Whether an element's children may be indented: no non-whitespace
    /// text, and not listed in suppress-indentation.
    fn indentable(&self, node: &Node, children: &[Node]) -> bool {
        if !self.params.indent || node.name().is_some_and(|n| self.suppress.contains(&key(n))) {
            return false;
        }
        if self.html_like() {
            let inline = |n: &Node| {
                n.kind() == NodeKind::Element
                    && n.name().is_some_and(|q| HTML_INLINE.contains(&q.local_name().to_ascii_lowercase().as_str()))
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

    fn node(&mut self, root: &Node, budget: &WorkBudget, out: &mut String) -> Result<()> {
        let mut stack = vec![Step::Visit(root.clone(), 0, false)];
        while let Some(step) = stack.pop() {
            check_length(out, self.params)?;
            budget.spend(1)?;
            let (node, depth, preserve) = match step {
                Step::Close(name, depth, indented) => {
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
                    let raw = self.html_like()
                        && self.params.method == Method::Html
                        && node.parent().is_some_and(|p| self.is_html_element(&p))
                        && parent_name.as_ref().is_some_and(|n| {
                            matches!(n.local_name().to_ascii_lowercase().as_str(), "script" | "style")
                        });
                    let text = node.string_value();
                    // cdata-section-elements applies to HTML only in XML
                    // islands, i.e. outside HTML elements (§7.4.4).
                    let in_html =
                        self.params.method == Method::Html && node.parent().is_some_and(|p| self.is_html_element(&p));
                    if cdata && self.params.method != Method::Text && !in_html {
                        self.cdata_text(&text, out)?;
                    } else if raw {
                        self.raw_text(&text, out)?;
                    } else {
                        self.text(&text, out)?;
                    }
                }
                NodeKind::Comment if self.params.method != Method::Text => {
                    out.push_str("<!--");
                    self.literal(&node.string_value(), out)?;
                    out.push_str("-->");
                }
                NodeKind::ProcessingInstruction if self.params.method != Method::Text => {
                    out.push_str("<?");
                    self.literal(node.name().map(|n| n.local_name()).unwrap_or(""), out)?;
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
            self.literal(&name, out)?;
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
            if html && self.params.escape_uri_attributes && is_uri_attribute(element, &lower) {
                let value = self.params.normalize_nfc.map_or_else(|| value.clone(), |f| f(&value));
                self.attribute_value(&escape_uri(&value), out)?;
            } else {
                self.attribute_value(&value, out)?;
            }
            out.push('"');
        }
        Ok(())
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
        let name = self.element_name(node);
        out.push('<');
        self.literal(&name, out)?;
        for (prefix, uri) in self.declarations(node, depth) {
            match prefix {
                Some(p) => {
                    out.push_str(" xmlns:");
                    out.push_str(&p);
                }
                None => out.push_str(" xmlns"),
            }
            out.push_str("=\"");
            self.attribute_value(&uri, out)?;
            out.push('"');
        }
        let html = self.is_html_element(node);
        let local = node.name().map(|n| n.local_name().to_ascii_lowercase()).unwrap_or_default();
        self.attributes(node, html, &local, out)?;
        let mut children: Vec<Node> = node.children().collect();
        let meta = self.params.include_content_type && html && local == "head";
        if meta {
            // The generated meta element replaces existing ones (§7.4.13).
            children.retain(|c| !is_content_type_meta(c));
        }
        let preserve = match node.attribute(Some(namespaces::XML), "space").map(|a| a.string_value()).as_deref() {
            Some("preserve") => true,
            Some("default") => false,
            _ => preserve,
        } || node.name().is_some_and(|n| self.suppress.contains(&key(n)));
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
            out.push_str(if self.params.method == Method::Html { "\">" } else { "\" />" });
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
fn json_string(s: &str, params: &OutputParams, out: &mut String) {
    let max_char = params.max_char().unwrap_or(0x10FFFF);
    out.push('"');
    for c in s.chars() {
        if let Some(m) = params.character_map.get(&c) {
            out.push_str(m);
            continue;
        }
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
    out.push('"');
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
        a => json_string(&a.string_value(), params, out),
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
                    ..OutputParams::default()
                };
                let text = markup(&[Item::Node(n.clone())], &node_params, budget)?;
                json_string(&text, params, out);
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
                    json_string(&name, params, &mut rendered);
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
