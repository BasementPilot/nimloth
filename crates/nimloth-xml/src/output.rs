//! Serialization of XDM sequences (XSLT and XQuery Serialization 3.1):
//! the `xml`, `xhtml`, `html`, `text`, `json` and `adaptive` output
//! methods with the parameters that apply to string output.
//!
//! Every traversal uses an explicit work list, so arbitrarily deep trees
//! and nested maps or arrays cannot overflow the call stack.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::Range;

mod items;
mod layout;

pub use items::ItemWriter;

use layout::{Element, Layout, NODE, Space, new_line};
use nimloth_xdm::budget::digits_cost;
use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::chars::{is_public_id_char, is_xml_char, is_xml11_restricted_char};
use nimloth_xdm::node::construct::{Markup, StartTag, TreePart};
use nimloth_xdm::{AtomicValue, Error, Item, Node, NodeKind, QName, Result, WorkBudget, namespaces};

/// An output method.
#[non_exhaustive]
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
#[non_exhaustive]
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

/// Every method sets one option and returns the rest unchanged.
impl OutputParams {
    /// Sets [`method`](Self#structfield.method).
    #[must_use]
    pub fn method(mut self, method: Method) -> Self {
        self.method = method;
        self
    }

    /// Sets [`indent`](Self#structfield.indent).
    #[must_use]
    pub fn indent(mut self, indent: bool) -> Self {
        self.indent = indent;
        self
    }

    /// Sets [`omit_xml_declaration`](Self#structfield.omit_xml_declaration).
    #[must_use]
    pub fn omit_xml_declaration(mut self, omit_xml_declaration: bool) -> Self {
        self.omit_xml_declaration = omit_xml_declaration;
        self
    }

    /// Sets [`standalone`](Self#structfield.standalone).
    #[must_use]
    pub fn standalone(mut self, standalone: impl Into<Option<bool>>) -> Self {
        self.standalone = standalone.into();
        self
    }

    /// Sets [`version`](Self#structfield.version).
    #[must_use]
    pub fn version(mut self, version: impl Into<Option<String>>) -> Self {
        self.version = version.into();
        self
    }

    /// Sets [`html_version`](Self#structfield.html_version).
    #[must_use]
    pub fn html_version(mut self, html_version: impl Into<Option<String>>) -> Self {
        self.html_version = html_version.into();
        self
    }

    /// Sets [`default_html_version`](Self#structfield.default_html_version).
    #[must_use]
    pub fn default_html_version(mut self, default_html_version: impl Into<Option<String>>) -> Self {
        self.default_html_version = default_html_version.into();
        self
    }

    /// Sets [`encoding`](Self#structfield.encoding).
    #[must_use]
    pub fn encoding(mut self, encoding: impl Into<String>) -> Self {
        self.encoding = encoding.into();
        self
    }

    /// Sets [`byte_order_mark`](Self#structfield.byte_order_mark).
    #[must_use]
    pub fn byte_order_mark(mut self, byte_order_mark: impl Into<Option<bool>>) -> Self {
        self.byte_order_mark = byte_order_mark.into();
        self
    }

    /// Sets [`doctype_system`](Self#structfield.doctype_system).
    #[must_use]
    pub fn doctype_system(mut self, doctype_system: impl Into<Option<String>>) -> Self {
        self.doctype_system = doctype_system.into();
        self
    }

    /// Sets [`doctype_public`](Self#structfield.doctype_public).
    #[must_use]
    pub fn doctype_public(mut self, doctype_public: impl Into<Option<String>>) -> Self {
        self.doctype_public = doctype_public.into();
        self
    }

    /// Sets [`cdata_section_elements`](Self#structfield.cdata_section_elements).
    #[must_use]
    pub fn cdata_section_elements(mut self, cdata_section_elements: Vec<QName>) -> Self {
        self.cdata_section_elements = cdata_section_elements;
        self
    }

    /// Sets [`suppress_indentation`](Self#structfield.suppress_indentation).
    #[must_use]
    pub fn suppress_indentation(mut self, suppress_indentation: Vec<QName>) -> Self {
        self.suppress_indentation = suppress_indentation;
        self
    }

    /// Sets [`item_separator`](Self#structfield.item_separator).
    #[must_use]
    pub fn item_separator(mut self, item_separator: impl Into<Option<String>>) -> Self {
        self.item_separator = item_separator.into();
        self
    }

    /// Sets [`character_map`](Self#structfield.character_map).
    #[must_use]
    pub fn character_map(mut self, character_map: HashMap<char, String>) -> Self {
        self.character_map = character_map;
        self
    }

    /// Sets [`allow_duplicate_names`](Self#structfield.allow_duplicate_names).
    #[must_use]
    pub fn allow_duplicate_names(mut self, allow_duplicate_names: bool) -> Self {
        self.allow_duplicate_names = allow_duplicate_names;
        self
    }

    /// Sets [`json_node_output_method`](Self#structfield.json_node_output_method).
    #[must_use]
    pub fn json_node_output_method(mut self, json_node_output_method: Method) -> Self {
        self.json_node_output_method = json_node_output_method;
        self
    }

    /// Sets [`include_content_type`](Self#structfield.include_content_type).
    #[must_use]
    pub fn include_content_type(mut self, include_content_type: bool) -> Self {
        self.include_content_type = include_content_type;
        self
    }

    /// Sets [`media_type`](Self#structfield.media_type).
    #[must_use]
    pub fn media_type(mut self, media_type: impl Into<Option<String>>) -> Self {
        self.media_type = media_type.into();
        self
    }

    /// Sets [`escape_uri_attributes`](Self#structfield.escape_uri_attributes).
    #[must_use]
    pub fn escape_uri_attributes(mut self, escape_uri_attributes: bool) -> Self {
        self.escape_uri_attributes = escape_uri_attributes;
        self
    }

    /// Sets [`undeclare_prefixes`](Self#structfield.undeclare_prefixes).
    #[must_use]
    pub fn undeclare_prefixes(mut self, undeclare_prefixes: bool) -> Self {
        self.undeclare_prefixes = undeclare_prefixes;
        self
    }

    /// Sets [`normalization`](Self#structfield.normalization).
    #[must_use]
    pub fn normalization(mut self, normalization: impl Into<Option<Normalization>>) -> Self {
        self.normalization = normalization.into();
        self
    }

    /// Sets [`max_length`](Self#structfield.max_length).
    #[must_use]
    pub fn max_length(mut self, max_length: usize) -> Self {
        self.max_length = max_length;
        self
    }

    /// Sets [`normalize_nfc`](Self#structfield.normalize_nfc).
    #[must_use]
    pub fn normalize_nfc(mut self, normalize_nfc: impl Into<Option<fn(&str) -> String>>) -> Self {
        self.normalize_nfc = normalize_nfc.into();
        self
    }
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
    /// Whether text is written without character mapping and normalization.
    fn is_direct(&self) -> bool {
        self.character_map.is_empty() && self.normalization.is_none()
    }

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
        if self.is_direct() {
            return out.push_str(s);
        }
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
        requested.is_none_or(|v| v.trim_matches(is_xml_whitespace).parse::<f64>().is_ok_and(|v| v >= 5.0))
    }

    /// Checks the combinations of parameters of the markup methods
    /// (Serialization 3.1 §5.1.1, §5.1.6, §5.1.8, §7.4.1).
    fn check_markup(&self) -> Result<()> {
        let version = self.version.as_deref().unwrap_or("1.0").trim_matches(is_xml_whitespace);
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
                let requested =
                    requested.or(self.default_html_version.as_deref()).unwrap_or("5").trim_matches(is_xml_whitespace);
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

    /// The output encoding, or an error (`SESU0007`) for encodings Nimloth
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
///
/// # Errors
///
/// A serialization error (`SENR0001`, `SERE0021` and others) if the items or parameters do not fit
/// the output method, and `err:XPDY0130` beyond `max_length`.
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
///
/// # Errors
///
/// Those of [`serialize_sequence`]; `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008`
/// if it was cancelled.
pub fn serialize_sequence_within(items: &[Item], params: &OutputParams, budget: &WorkBudget) -> Result<String> {
    let out = serialized(items, params, budget)?;
    // What came last was not looked at yet.
    check_length(&out, params)?;
    Ok(out)
}

fn serialized(items: &[Item], params: &OutputParams, budget: &WorkBudget) -> Result<String> {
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
            let separator = params.item_separator.as_deref().unwrap_or("\n");
            let node_params = adaptive_node_params(params);
            let mut out = String::new();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(separator);
                }
                crate::serialize::adaptive(item, &mut out, Some(&node_params), params.max_length, budget)?;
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
    let mut out = String::new();
    writer.params.check_markup()?;
    writer.top.elements = is_entity_wanted(&writer.params).then_some(0);
    declaration(&writer.params, &mut out);
    let mut markup = ItemMarkup::new(writer);
    for item in items {
        markup.item(item, budget, &mut out)?;
    }
    markup.finish(&mut out)?;
    Ok(out)
}

/// The items without arrays, whose members take their places.
fn flattened(items: &[Item], params: &OutputParams, budget: &WorkBudget) -> Result<Vec<Item>> {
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
    Ok(flat)
}

/// Writes the items of a sequence as markup or text.
struct ItemMarkup<'a> {
    writer: Writer<'a>,
    any: bool,
    previous_atomic: bool,
}

impl<'a> ItemMarkup<'a> {
    fn new(writer: Writer<'a>) -> Self {
        Self { writer, any: false, previous_atomic: false }
    }

    fn item(&mut self, item: &Item, budget: &WorkBudget, out: &mut String) -> Result<()> {
        if !matches!(item, Item::Array(_)) {
            budget.spend(1)?;
            return self.single(item, budget, out);
        }
        for item in flattened(std::slice::from_ref(item), &self.writer.params, budget)? {
            self.single(&item, budget, out)?;
        }
        Ok(())
    }

    /// Writes an item that is not an array.
    fn single(&mut self, item: &Item, budget: &WorkBudget, out: &mut String) -> Result<()> {
        let writer = &mut self.writer;
        check_length(out, &writer.params)?;
        let separator = writer.params.item_separator.clone();
        if std::mem::replace(&mut self.any, true) {
            if let Some(separator) = separator.as_ref().filter(|s| !s.is_empty()) {
                // It is a text node of the document (§2).
                if writer.top.elements.is_some() {
                    return Err(not_an_entity());
                }
                writer.top_text(separator);
                writer.text(separator, out)?;
            }
        }
        match item {
            Item::Atomic(a) => {
                budget.spend(digits_cost(a))?;
                let value = a.string_value_cow();
                let space = if self.previous_atomic && separator.is_none() { " " } else { "" };
                // Text of zero length is no node (§2).
                if writer.top.elements.is_some() && !(space.is_empty() && value.is_empty()) {
                    return Err(not_an_entity());
                }
                writer.top_text(&value);
                writer.text(space, out)?;
                writer.text(&value, out)?;
                self.previous_atomic = true;
                Ok(())
            }
            Item::Node(n) => {
                self.previous_atomic = false;
                match n.kind() {
                    NodeKind::Attribute => Err(not_serializable("an attribute node")),
                    NodeKind::Namespace => Err(not_serializable("a namespace node")),
                    _ => writer.item(n, budget, out),
                }
            }
            Item::Map(_) => Err(not_serializable("a map")),
            Item::Function(_) => Err(not_serializable("a function item")),
            Item::Array(_) => Ok(()),
        }
    }

    /// Writes what is left after the last item.
    fn finish(&mut self, out: &mut String) -> Result<()> {
        self.writer.flush(out)?;
        match self.writer.top.elements {
            Some(0) => Err(not_an_entity()),
            _ => Ok(()),
        }
    }
}

/// Whether the result must be a document with one element and no text at the
/// top.
fn is_entity_wanted(params: &OutputParams) -> bool {
    matches!(params.method, Method::Xml | Method::Xhtml)
        && (params.doctype_system.is_some() || params.standalone.is_some())
}

/// Encodes a part of a result. `first` is whether none came before.
fn encode_part(params: &OutputParams, text: &str, first: &mut bool) -> Result<Vec<u8>> {
    let mut bytes = params.encode(text)?;
    if !std::mem::replace(first, false) {
        // There is only one byte order mark.
        let mark = params.encode("")?.len();
        bytes.drain(..mark);
    }
    Ok(bytes)
}

/// Writes the XML declaration, if there is to be one.
fn declaration(params: &OutputParams, out: &mut String) {
    if !params.omit_xml_declaration && matches!(params.method, Method::Xml | Method::Xhtml) {
        out.push_str("<?xml version=\"");
        out.push_str(params.version.as_deref().map_or("1.0", |v| v.trim_matches(is_xml_whitespace)));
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
    /// The parameters of the result.
    params: OutputParams,
    /// Writes markup or text. For `json` that becomes a string, and its
    /// parameters are others.
    writer: Writer<'static>,
    /// What was written, but not taken.
    text: String,
    /// Whether something was written.
    begun: bool,
    /// Whether nothing was taken yet.
    first: bool,
    ended: bool,
}

impl fmt::Debug for PartWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartWriter").field("params", &self.params).finish_non_exhaustive()
    }
}

impl PartWriter {
    /// `None` if these parameters need the document as a whole: for `json` with
    /// a normalization form.
    ///
    /// # Errors
    ///
    /// The errors of parameters that [`serialize_to_bytes`] raises.
    pub fn new(params: OutputParams) -> Result<Option<Self>> {
        params.max_char()?;
        let markup = match params.method {
            // The string is normalized when it is complete.
            Method::Json if params.normalization.is_some() => return Ok(None),
            Method::Json => json_node_params(&params),
            Method::Adaptive => adaptive_node_params(&params),
            _ => params.clone(),
        };
        markup.check_markup()?;
        let elements = is_entity_wanted(&markup).then_some(0);
        let mut writer = Writer::of(Cow::Owned(markup));
        writer.lenient = params.method == Method::Adaptive;
        writer.top.elements = elements;
        Ok(Some(Self { params, writer, text: String::new(), begun: false, first: true, ended: false }))
    }

    /// The output method.
    pub fn method(&self) -> Method {
        self.params.method
    }

    /// Whether a text node can be in several parts.
    pub fn divides_text(&self) -> bool {
        let params = &self.writer.params;
        // Only text that is escaped is normalized together with what follows.
        let normalizes_raw = params.method == Method::Html && params.normalization.is_some();
        params.method == Method::Text || self.writer.cdata.is_empty() && !normalizes_raw
    }

    /// Writes the next part.
    ///
    /// # Errors
    ///
    /// Those of [`serialize_to_bytes`].
    pub fn part(&mut self, part: &TreePart, budget: &WorkBudget) -> Result<()> {
        if !std::mem::replace(&mut self.begun, true) {
            declaration(&self.writer.params, &mut self.text);
        }
        self.writer.part(part, budget, &mut self.text)
    }

    /// Writes what follows the parts node by node. [`divides_text`](Self::divides_text) must be
    /// true for that.
    ///
    /// # Errors
    ///
    /// Those of [`serialize_to_bytes`].
    pub fn markup(&mut self, markup: &Markup<'_>) -> Result<()> {
        check_length(&self.text, &self.writer.params)?;
        self.writer.markup(markup, &mut self.text)
    }

    /// Writes what is still left after the last part.
    ///
    /// # Errors
    ///
    /// Those of [`serialize_to_bytes`].
    pub fn end(&mut self) -> Result<()> {
        self.writer.flush(&mut self.text)?;
        if self.writer.top.elements == Some(0) {
            return Err(not_an_entity());
        }
        self.ended = true;
        check_length(&self.text, &self.writer.params)
    }

    /// How many bytes [`take_text`](Self::take_text) has to give, without those that JSON adds.
    pub fn waiting(&self) -> usize {
        self.text.len()
    }

    /// What was written since the last time.
    ///
    /// # Errors
    ///
    /// Characters that JSON cannot have.
    pub fn take_text(&mut self) -> Result<String> {
        let text = self.converted()?;
        self.first = false;
        Ok(text)
    }

    /// The same in the encoding.
    ///
    /// # Errors
    ///
    /// Those of [`take_text`](Self::take_text) and [`OutputParams::encode`].
    pub fn take_bytes(&mut self) -> Result<Vec<u8>> {
        let text = self.converted()?;
        encode_part(&self.params, &text, &mut self.first)
    }

    fn converted(&mut self) -> Result<String> {
        let text = std::mem::take(&mut self.text);
        if self.params.method != Method::Json {
            return Ok(text);
        }
        let mut json = String::from(if self.first { "\"" } else { "" });
        json_characters(&text, &self.params, &mut json)?;
        if self.ended {
            json.push('"');
        }
        Ok(json)
    }
}

/// The parameters for a node in a map or array of the adaptive method.
fn adaptive_node_params(params: &OutputParams) -> OutputParams {
    params.clone().method(Method::Xml).item_separator(None::<String>)
}

/// The parameters for a node in JSON. Only the method is passed on; others keep
/// their defaults (§9.1.15).
fn json_node_params(params: &OutputParams) -> OutputParams {
    OutputParams::default()
        .method(params.json_node_output_method)
        .max_length(params.max_length)
        .normalize_nfc(params.normalize_nfc)
        .default_html_version(params.default_html_version.clone())
}

/// A node as the adaptive method writes it (§10), with [`adaptive_node_params`].
pub(crate) fn node_markup(node: &Node, params: &OutputParams, budget: &WorkBudget) -> Result<String> {
    let writer = Writer { lenient: true, ..Writer::new(params) };
    match node.kind() {
        NodeKind::Attribute | NodeKind::Namespace => {
            let mut out = String::new();
            writer.name(&crate::serialize::written_name(node), &mut out)?;
            out.push_str("=\"");
            writer.attribute_value(&node.string_value_cow(), &mut out)?;
            out.push('"');
            Ok(out)
        }
        _ => write_markup(&[Item::Node(node.clone())], writer, budget),
    }
}

/// The result has to be a well-formed document entity: one element and no text at the top level.
fn not_an_entity() -> Error {
    Error::new("SEPM0004", "doctype-system and standalone require a document with a single element and no text")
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
/// (§7.4.3). Without those that nobody sees, such as `script`, which is in most heads.
const HTML_INLINE: [&str; 59] = [
    "a", "abbr", "acronym", "applet", "audio", "b", "basefont", "bdi", "bdo", "big", "br", "button", "canvas", "cite",
    "code", "data", "datalist", "del", "dfn", "em", "embed", "font", "i", "iframe", "img", "input", "ins", "kbd",
    "keygen", "label", "map", "mark", "math", "meter", "noscript", "object", "output", "picture", "progress", "q",
    "ruby", "s", "samp", "select", "slot", "small", "span", "strike", "strong", "sub", "sup", "svg", "textarea",
    "time", "tt", "u", "var", "video", "wbr",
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

/// Whether a text has only white space of XML; no-break spaces and others are text.
fn is_space(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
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

/// An open element whose start tag was written.
struct Written {
    /// Where its name starts in the names of the open elements.
    name: usize,
    /// Whether its start tag ended, because it has content.
    has_content: bool,
    /// What an element without content has instead of an end tag.
    empty: Empty,
    /// Whether it has children other than text.
    has_nodes: bool,
    /// Whether the content of `script` or `style` is not escaped (§7.2).
    raw: bool,
}

/// How elements without content end.
#[derive(Clone, Copy)]
enum Empty {
    /// `/>`
    Closed,
    /// `>` or ` />` for elements of HTML that never have content.
    Void,
    EndTag,
}

/// What came before at the top of a document.
#[derive(Default)]
struct Top {
    /// Whether the children of a document node are written, and not a node of its
    /// own.
    document: bool,
    any: bool,
    /// Whether there was text other than white space.
    text: bool,
    /// Whether it was the last thing.
    after_text: bool,
    /// How many elements there were, if it must be exactly one, without text.
    elements: Option<usize>,
}

struct Writer<'a> {
    params: Cow<'a, OutputParams>,
    max_char: u32,
    /// Whether names and comments with characters that the encoding lacks
    /// are written with references, although these mean nothing there.
    lenient: bool,
    doctype_written: bool,
    open: Vec<Written>,
    /// The names of the open elements, one after the other.
    names: String,
    /// Whether the version of HTML is 5.0.
    html5: bool,
    top: Top,
    /// Decides about indentation, if there is any.
    layout: Option<Box<Layout>>,
    /// The innermost elements while there is none.
    surroundings: Vec<Element>,
    /// How many open elements are left out.
    skipped: usize,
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

/// An element that starts: a node, or one of a document under construction.
trait Tag {
    fn name(&self) -> Option<&QName>;
    /// Whether it declares namespaces.
    fn declares(&self) -> bool;
    fn declarations(&self) -> Vec<(Option<&str>, &str)>;
    /// All its namespaces, if it is at the top.
    fn in_scope(&self) -> Vec<(Option<String>, String)>;
    /// Calls `f` with the attributes.
    fn attributes(&self, f: &mut dyn FnMut(&QName, &str) -> Result<()>) -> Result<()>;
    /// Whether an attribute fulfils a condition.
    fn any_attribute(&self, f: &mut dyn FnMut(&QName, &str) -> bool) -> bool;
    /// Whether its type is one for text and elements.
    fn is_mixed(&self) -> bool;
}

impl Tag for Node {
    fn name(&self) -> Option<&QName> {
        Node::name(self)
    }

    fn declares(&self) -> bool {
        self.has_namespace_declarations()
    }

    fn declarations(&self) -> Vec<(Option<&str>, &str)> {
        self.namespace_declarations()
    }

    fn in_scope(&self) -> Vec<(Option<String>, String)> {
        self.in_scope_namespaces()
    }

    fn attributes(&self, f: &mut dyn FnMut(&QName, &str) -> Result<()>) -> Result<()> {
        Node::attributes(self).try_for_each(|a| a.name().map_or(Ok(()), |name| f(name, &a.string_value_cow())))
    }

    fn any_attribute(&self, f: &mut dyn FnMut(&QName, &str) -> bool) -> bool {
        Node::attributes(self).any(|a| a.name().is_some_and(|name| f(name, &a.string_value_cow())))
    }

    fn is_mixed(&self) -> bool {
        self.document().is_typed() && self.type_annotation().is_some_and(|ty| ty.is_mixed())
    }
}

impl Tag for StartTag<'_> {
    fn name(&self) -> Option<&QName> {
        Some(self.name)
    }

    fn declares(&self) -> bool {
        !self.declarations.is_empty()
    }

    fn declarations(&self) -> Vec<(Option<&str>, &str)> {
        self.declarations.to_vec()
    }

    fn in_scope(&self) -> Vec<(Option<String>, String)> {
        self.declarations.iter().map(|(p, u)| (p.map(str::to_owned), (*u).to_owned())).collect()
    }

    fn attributes(&self, f: &mut dyn FnMut(&QName, &str) -> Result<()>) -> Result<()> {
        StartTag::attributes(self).try_for_each(|(name, value)| f(name, value))
    }

    fn any_attribute(&self, f: &mut dyn FnMut(&QName, &str) -> bool) -> bool {
        StartTag::attributes(self).any(|(name, value)| f(name, value))
    }

    fn is_mixed(&self) -> bool {
        self.is_mixed
    }
}

/// Whether a child of `head` is `<meta http-equiv="Content-Type">`.
fn is_content_type_meta(tag: &impl Tag) -> bool {
    tag.name().is_some_and(|n| n.local_name().eq_ignore_ascii_case("meta"))
        && tag.any_attribute(&mut |name, value| {
            name.local_name().eq_ignore_ascii_case("http-equiv")
                && value.trim_matches(is_xml_whitespace).eq_ignore_ascii_case("content-type")
        })
}

/// The local name of an element in lower case.
fn lower_name(name: Option<&QName>) -> Cow<'_, str> {
    let local = name.map(QName::local_name).unwrap_or_default();
    match local.bytes().any(|b| b.is_ascii_uppercase()) {
        true => Cow::Owned(local.to_ascii_lowercase()),
        false => Cow::Borrowed(local),
    }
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
            open: Vec::new(),
            names: String::new(),
            html5: params.is_html5(),
            top: Top::default(),
            layout: (params.indent && params.method != Method::Text).then(Box::default),
            surroundings: Vec::new(),
            skipped: 0,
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
        self.html_like() && self.html5
    }

    /// Adds the name of an element as it is written.
    fn add_name(&self, name: Option<&QName>, out: &mut String) {
        let Some(name) = name else { return };
        let drops = self.drops_prefixes() && name.namespace().is_some_and(is_unprefixed_namespace);
        if let Some(prefix) = name.prefix().filter(|_| !drops) {
            out.push_str(prefix);
            out.push(':');
        }
        out.push_str(name.local_name());
    }

    /// Whether an element needs no declarations: it makes none, and its name has the
    /// default namespace that there is.
    fn declares_nothing(&self, tag: &impl Tag, depth: usize) -> bool {
        let Some(name) = tag.name() else { return false };
        if depth == 0 || tag.declares() {
            return false;
        }
        if !self.drops_prefixes() {
            return true;
        }
        // What elements before this one declared must not count any more.
        if self.written.last().is_some_and(|(d, _)| *d >= depth) {
            return false;
        }
        let uri = name.namespace().unwrap_or_default();
        let needs_default = name.prefix().is_none() || is_unprefixed_namespace(uri);
        let default = || self.bindings.get(&None).and_then(|uris| uris.last()).map_or("", String::as_str);
        (!needs_default || default() == uri) && !tag.any_attribute(&mut |name, _| name.prefix().is_some())
    }

    /// The namespace declarations to write for an element.
    fn declarations(&mut self, tag: &impl Tag, depth: usize) -> Vec<(Option<String>, String)> {
        let own: Vec<(Option<String>, String)> = if depth == 0 {
            tag.in_scope().into_iter().filter(|(p, _)| p.as_deref() != Some("xml")).collect()
        } else {
            // Prefixes are only undeclared on request (§5.1.8).
            let undeclare = self.params.undeclare_prefixes && self.is_xml();
            let written = |(p, u): &(Option<&str>, &str)| undeclare || p.is_none() || !u.is_empty();
            let declarations = tag.declarations().into_iter().filter(written);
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
        if let Some(name) = tag.name() {
            let uri = name.namespace().unwrap_or_default();
            if name.prefix().is_none() || is_unprefixed_namespace(uri) {
                wanted.push((None, uri.to_owned()));
            }
        }
        tag.any_attribute(&mut |name, _| {
            if let (Some(prefix), Some(uri)) = (name.prefix(), name.namespace()) {
                if prefix != "xml" && is_unprefixed_namespace(uri) {
                    wanted.push((Some(prefix.to_owned()), uri.to_owned()));
                }
            }
            false
        });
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
        let html5 = self.html5;
        HTML_VOID.contains(&local)
            || (html5 && HTML_5_VOID.contains(&local))
            || ((!html5 || self.params.method == Method::Html) && HTML_4_VOID.contains(&local))
    }

    /// Whether a name is that of an HTML element for the html/xhtml methods: in no
    /// namespace (html) or in the XHTML namespace (xhtml, and html from
    /// version 5.0 on).
    fn is_html_element(&self, name: Option<&QName>) -> bool {
        if !matches!(self.params.method, Method::Html | Method::Xhtml) {
            return false;
        }
        let ns = name.and_then(QName::namespace);
        match self.params.method {
            Method::Html => ns.is_none() || (ns == Some(namespaces::XHTML) && self.html5),
            // At version 5.0 a name in no namespace also qualifies (§6).
            Method::Xhtml => ns == Some(namespaces::XHTML) || (ns.is_none() && self.html5),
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
        let version_1_0 = self.params.version.as_deref().is_none_or(|v| v.trim_matches(is_xml_whitespace) == "1.0");
        let (code, allowed) = if self.is_xml() {
            let allowed = if version_1_0 { is_xml_char(c) } else { !literal || !is_xml11_restricted_char(c) };
            ("SERE0006", allowed)
        } else {
            let control = is_xml11_restricted_char(c) || c == '\u{85}';
            ("SERE0014", !control || self.params.method != Method::Html || self.html5)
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
        if self.params.is_direct() {
            if self.params.method == Method::Text {
                out.push_str(s);
                return Ok(());
            }
            return self.escaped_text(s, out);
        }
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
        // Most texts have no character that is written differently.
        let plain =
            s.bytes().position(|b| !matches!(b, b' '..=b'~' | b'\n' | b'\t') || matches!(b, b'&' | b'<' | b'>'));
        let (plain, rest) = s.split_at_checked(plain.unwrap_or(s.len())).unwrap_or(("", s));
        out.push_str(plain);
        for c in rest.chars() {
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
        if self.params.is_direct() {
            return self.literal(s, out);
        }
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
        // Printable ASCII can always be written.
        for c in s.chars().filter(|c| !matches!(c, ' '..='~')) {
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
    /// written as references between sections (§5.1.5), and carriage returns,
    /// which would become line feeds (§5).
    fn cdata_text(&self, s: &str, out: &mut String) -> Result<()> {
        let s = &*self.params.normalized(s);
        self.params.check_start(s)?;
        let mut open = false;
        let mut brackets = 0;
        for (i, c) in s.char_indices() {
            if c == '\r' || needs_reference(c, self.max_char) {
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
        if self.params.is_direct() {
            return self.escaped_value(s, out);
        }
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
        let plain = s.bytes().position(|b| !matches!(b, b' '..=b'~') || matches!(b, b'&' | b'<' | b'>' | b'"'));
        let (plain, rest) = s.split_at_checked(plain.unwrap_or(s.len())).unwrap_or(("", s));
        out.push_str(plain);
        let mut chars = rest.chars().peekable();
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

    fn doctype(&mut self, tag: &impl Tag, out: &mut String) {
        if self.doctype_written {
            return;
        }
        self.doctype_written = true;
        let mut name = String::new();
        self.add_name(tag.name(), &mut name);
        // Text before the first element may only be whitespace (§6.1.7,
        // §7.4.6).
        let html5 = self.html_like() && self.html5 && self.is_html_element(tag.name()) && !self.top.text;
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
    fn suppresses_indentation(&self, name: Option<&QName>) -> bool {
        let Some(name) = name.filter(|_| !self.suppress.is_empty()) else { return false };
        if self.suppress.contains(&key(name)) {
            return true;
        }
        let known = self.is_html_element(Some(name)) || name.namespace().is_some_and(is_unprefixed_namespace);
        self.params.method == Method::Html
            && known
            && self.suppress.iter().any(|(namespace, local)| {
                namespace.as_deref() == name.namespace() && local.eq_ignore_ascii_case(name.local_name())
            })
    }

    /// What matters about an element that starts.
    fn element(&self, tag: &impl Tag, around: Option<Element>) -> Element {
        let name = tag.name();
        // The names of elements only matter for HTML.
        let local = if self.html_like() { lower_name(name) } else { Cow::Borrowed("") };
        let html = self.is_html_element(name);
        // Before HTML 5, elements of XHTML are unknown ones for the html method
        // (§7.1), but the rule for the head speaks of every `head` (§7.4.13).
        let foreign = !html && self.params.method == Method::Html && name.is_some_and(is_xhtml);
        let formatted = matches!(&*local, "pre" | "script" | "style" | "title" | "textarea");
        let mut preserve = around.is_some_and(|a| a.preserve);
        tag.any_attribute(&mut |name, value| {
            let is_space = name.is(Some(namespaces::XML), "space");
            match value {
                "preserve" if is_space => preserve = true,
                "default" if is_space => preserve = false,
                _ => {}
            }
            is_space
        });
        Element {
            meta: self.params.include_content_type && (html || foreign) && local == "head",
            sealed: around.is_some_and(|a| a.sealed) || formatted || self.suppresses_indentation(name),
            preserve,
            // §5.1.4
            mixed: tag.is_mixed(),
            inline: self.html_like() && HTML_INLINE.contains(&&*local),
        }
    }

    /// Whether nothing is escaped in the innermost element.
    fn is_raw(&self) -> bool {
        self.open.last().is_some_and(|o| o.raw)
    }

    /// Writes a part of a document.
    fn part(&mut self, part: &TreePart, budget: &WorkBudget, out: &mut String) -> Result<()> {
        /// What is left to do: a node with its depth, and whether it started
        /// before and goes on later; or the end of an element.
        enum Left {
            Node(Node, usize, bool, bool),
            End,
        }
        self.top.document = true;
        let mut stack = vec![Left::Node(part.root.clone(), 0, true, true)];
        while let Some(left) = stack.pop() {
            let (node, depth, started, open) = match left {
                Left::Node(node, depth, started, open) => (node, depth, started, open),
                Left::End => {
                    self.end(out)?;
                    continue;
                }
            };
            budget.spend(1)?;
            let is_whole = !started && !open;
            if is_whole {
                self.node(&node, budget, out)?;
                continue;
            }
            let children: Vec<Node> = node.children().collect();
            if node.kind() == NodeKind::Element {
                if !started {
                    if children.is_empty() {
                        continue;
                    }
                    self.node_starts(&node, out)?;
                }
                if !open {
                    stack.push(Left::End);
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

    /// Writes an item of a sequence.
    fn item(&mut self, node: &Node, budget: &WorkBudget, out: &mut String) -> Result<()> {
        // All items are in one document (§2).
        let Top { elements, text, after_text, .. } = self.top;
        self.top = Top { document: node.kind() == NodeKind::Document, any: false, text, after_text, elements };
        self.node(node, budget, out)
    }

    /// Writes a node with all that is in it.
    fn node(&mut self, root: &Node, budget: &WorkBudget, out: &mut String) -> Result<()> {
        // `None` ends an element.
        let mut stack = vec![Some(root.clone())];
        while let Some(step) = stack.pop() {
            check_length(out, &self.params)?;
            budget.spend(1)?;
            let Some(node) = step else {
                self.end(out)?;
                continue;
            };
            let has_children = matches!(node.kind(), NodeKind::Element | NodeKind::Document);
            if node.kind() == NodeKind::Element {
                stack.push(None);
            }
            if has_children {
                let first = stack.len();
                stack.extend(node.children().map(Some));
                stack.get_mut(first..).unwrap_or_default().reverse();
            }
            if node.kind() != NodeKind::Document {
                self.node_starts(&node, out)?;
            }
        }
        Ok(())
    }

    /// Takes the start of an element, or another node.
    fn node_starts(&mut self, node: &Node, out: &mut String) -> Result<()> {
        match node.kind() {
            NodeKind::Element => self.start(node, out),
            NodeKind::Text => {
                // An item has no parent here, whatever it was selected from (§2).
                let parent = if self.cdata.is_empty() || self.open.is_empty() { None } else { node.parent() };
                // cdata-section-elements applies to HTML only in XML
                // islands, i.e. outside HTML elements (§7.4.4).
                let cdata = parent.as_ref().and_then(Node::name).is_some_and(|name| {
                    self.cdata.contains(&key(name))
                        && !(self.params.method == Method::Html && self.is_html_element(Some(name)))
                });
                self.text_node(&node.string_value_cow(), node.unescaped_parts(), cdata, out)
            }
            kind => {
                let target = (kind == NodeKind::ProcessingInstruction)
                    .then(|| node.name().map(QName::local_name).unwrap_or_default());
                self.other(target, &node.string_value_cow(), out)
            }
        }
    }

    /// Takes a node of a document under construction.
    fn markup(&mut self, markup: &Markup<'_>, out: &mut String) -> Result<()> {
        match markup {
            Markup::Start(tag) => self.start(tag, out),
            Markup::End => self.end(out),
            Markup::Text(text) => self.text_node(text, &[], false, out),
            Markup::Unescaped(text) => self.text_node(text, std::slice::from_ref(&(0..text.len())), false, out),
            Markup::Comment(text) => self.other(None, text, out),
            Markup::ProcessingInstruction(target, data) => self.other(Some(target), data, out),
        }
    }

    /// Writes to `out`, or to what waits for a decision about indentation.
    fn to<T>(&mut self, out: &mut String, write: impl FnOnce(&mut Self, &mut String) -> T) -> T {
        let Some(layout) = self.layout.as_mut().filter(|l| l.waits()) else { return write(self, out) };
        let mut ahead = layout.take_ahead();
        let result = write(self, &mut ahead);
        if let Some(layout) = &mut self.layout {
            layout.put_back(ahead);
        }
        result
    }

    /// Whether the children of the innermost element are indented, if that is decided.
    fn indented(&self) -> Option<bool> {
        self.layout.as_ref().map_or(Some(false), |l| l.indented())
    }

    /// Starts a new line for something in the innermost element, if its children are
    /// indented.
    fn line(&mut self, depth: usize, out: &mut String) {
        match (self.indented(), &mut self.layout) {
            (Some(true), _) => self.to(out, |_, out| new_line(depth, out)),
            (None, Some(layout)) => layout.line(depth),
            _ => {}
        }
    }

    /// Prepares the innermost element for something that is not text. `forbids` is whether
    /// nothing may be indented next to it.
    fn arrange(&mut self, forbids: bool, out: &mut String) -> Result<()> {
        let Some(layout) = &mut self.layout else { return Ok(()) };
        if forbids {
            layout.forbid();
            layout.pass_on(out)?;
        }
        self.release(out)?;
        if let Some(layout) = &mut self.layout {
            layout.end_text();
        }
        Ok(())
    }

    /// Decides about the white space before something else.
    fn release(&mut self, out: &mut String) -> Result<()> {
        let held = self.layout.as_mut().map(|l| l.take_held()).unwrap_or_default();
        for Space { text, unescaped, cdata } in held {
            if let Some(layout) = &mut self.layout {
                layout.text(text.len());
                layout.pass_on(out)?;
            }
            match self.indented() {
                Some(true) => {}
                Some(false) => self.to(out, |w, out| w.characters(&text, &unescaped, cdata, out))?,
                None => {
                    let mut written = String::new();
                    let result = self.characters(&text, &unescaped, cdata, &mut written);
                    let result = result.and_then(|()| self.flush(&mut written)).map(|()| written);
                    if let Some(layout) = &mut self.layout {
                        layout.space(result);
                    }
                }
            }
        }
        Ok(())
    }

    /// Ends the start tag of the innermost element.
    fn has_content(&mut self, out: &mut String) {
        if self.open.last().is_some_and(|o| !o.has_content) {
            self.to(out, |_, out| out.push('>'));
        }
        if let Some(open) = self.open.last_mut() {
            open.has_content = true;
        }
    }

    /// Prepares for a node other than text.
    fn before_node(&mut self, out: &mut String) -> Result<()> {
        if !self.pending.is_empty() {
            self.to(out, Self::flush)?;
        }
        self.has_content(out);
        let depth = self.open.len();
        match self.open.last_mut() {
            Some(open) => {
                open.has_nodes = true;
                self.line(depth, out);
            }
            None => {
                let after_text = std::mem::replace(&mut self.top.after_text, false);
                let any = std::mem::replace(&mut self.top.any, true);
                if any && !after_text && self.top.document && self.params.indent {
                    new_line(depth, out);
                }
            }
        }
        Ok(())
    }

    fn start(&mut self, tag: &impl Tag, out: &mut String) -> Result<()> {
        if self.params.method == Method::Text {
            return Ok(());
        }
        let around = match &self.layout {
            Some(layout) => layout.innermost(),
            None => self.surroundings.last().copied(),
        };
        // The generated meta element replaces existing ones (§7.4.13).
        if self.skipped > 0 || around.is_some_and(|a| a.meta) && is_content_type_meta(tag) {
            self.skipped += 1;
            return Ok(());
        }
        let element = self.element(tag, around);
        self.arrange(element.inline, out)?;
        self.before_node(out)?;
        match &mut self.layout {
            Some(layout) => layout.start(element),
            None => self.surroundings.push(element),
        }
        let meta = self.to(out, |w, out| w.start_tag(tag, element, out))?;
        if let Some(foreign) = meta {
            self.meta(foreign, out)?;
        }
        if let Some(layout) = &mut self.layout {
            let mut amount = NODE;
            tag.any_attribute(&mut |_, value| {
                amount += NODE + value.len();
                false
            });
            layout.grow(amount);
            layout.pass_on(out)?;
        }
        Ok(())
    }

    /// Writes the start tag of an element up to its attributes. If a `meta` element
    /// has to follow, the result is whether that is foreign.
    fn start_tag(&mut self, tag: &impl Tag, element: Element, out: &mut String) -> Result<Option<bool>> {
        let depth = self.open.len();
        if depth == 0 {
            if let Some(count) = &mut self.top.elements {
                *count += 1;
                if *count > 1 {
                    return Err(not_an_entity());
                }
            }
            self.doctype(tag, out);
        }
        let name = self.names.len();
        let mut names = std::mem::take(&mut self.names);
        self.add_name(tag.name(), &mut names);
        self.names = names;
        let html = self.is_html_element(tag.name());
        let local = if html { lower_name(tag.name()) } else { Cow::Borrowed("") };
        out.push('<');
        self.name(self.names.get(name..).unwrap_or_default(), out)?;
        if !self.declares_nothing(tag, depth) {
            self.namespaces(tag, depth, out)?;
        }
        self.attributes(tag, html, &local, out)?;
        let is_html = self.params.method == Method::Html;
        let empty = match html {
            true if self.is_void(&local) => Empty::Void,
            _ if html || self.params.method == Method::Xhtml => Empty::EndTag,
            _ => Empty::Closed,
        };
        let raw = self.is_raw() || html && is_html && matches!(&*local, "script" | "style");
        self.open.push(Written { name, has_content: false, empty, has_nodes: false, raw });
        Ok(element.meta.then_some(!html))
    }

    fn namespaces(&mut self, tag: &impl Tag, depth: usize, out: &mut String) -> Result<()> {
        for (prefix, uri) in self.declarations(tag, depth) {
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
        Ok(())
    }

    /// The element `meta` with the encoding, in the namespace and with the prefix of
    /// the `head` that it is in. `foreign` is for one of XHTML that the html
    /// method does not know.
    fn meta(&mut self, foreign: bool, out: &mut String) -> Result<()> {
        self.has_content(out);
        self.line(self.open.len(), out);
        if let Some(layout) = &mut self.layout {
            layout.child();
        }
        self.to(out, |w, out| w.meta_tag(foreign, out))
    }

    fn meta_tag(&self, foreign: bool, out: &mut String) -> Result<()> {
        let Some(head) = self.open.last() else { return Ok(()) };
        let head = self.names.get(head.name..).unwrap_or_default();
        let prefix = head.split_once(':').map(|(p, _)| format!("{p}:")).unwrap_or_default();
        out.push_str(&format!("<{prefix}meta http-equiv=\"Content-Type\" content=\""));
        let media = self.params.media_type.as_deref().unwrap_or("text/html");
        // Character maps apply here as well (character-map-017 of the XSLT suite).
        self.attribute_value(&format!("{media}; charset={}", self.params.encoding), out)?;
        out.push_str(if self.params.method == Method::Html { "\">" } else { "\" />" });
        if foreign {
            out.push_str(&format!("</{prefix}meta>"));
        }
        Ok(())
    }

    fn end(&mut self, out: &mut String) -> Result<()> {
        if self.params.method == Method::Text {
            return Ok(());
        }
        if self.skipped > 0 {
            self.skipped -= 1;
            return Ok(());
        }
        self.surroundings.pop();
        if let Some(layout) = &mut self.layout {
            layout.complete();
            layout.pass_on(out)?;
            // The last white space is only dropped where the children are indented.
            self.release(out)?;
        }
        if let Some(layout) = &mut self.layout {
            layout.end_text();
            layout.pass_on(out)?;
        }
        let indented = self.indented() == Some(true);
        if let Some(layout) = &mut self.layout {
            layout.end();
        }
        self.to(out, |w, out| w.end_tag(indented, out))
    }

    fn end_tag(&mut self, indented: bool, out: &mut String) -> Result<()> {
        self.flush(out)?;
        let Some(element) = self.open.pop() else { return Ok(()) };
        let name = self.names.get(element.name..).unwrap_or_default();
        match element.empty {
            _ if element.has_content => {
                if indented && element.has_nodes {
                    new_line(self.open.len(), out);
                }
                out.push_str("</");
                out.push_str(name);
                out.push('>');
            }
            Empty::Closed => out.push_str("/>"),
            Empty::Void => out.push_str(if self.params.method == Method::Html { ">" } else { " />" }),
            Empty::EndTag => {
                out.push_str("></");
                out.push_str(name);
                out.push('>');
            }
        }
        self.names.truncate(element.name);
        Ok(())
    }

    /// Takes a text node, or a part of one. `unescaped` are the parts that are written as they are.
    fn text_node(&mut self, text: &str, unescaped: &[Range<usize>], cdata: bool, out: &mut String) -> Result<()> {
        if self.params.method == Method::Text {
            return self.characters(text, &[], false, out);
        }
        if self.skipped > 0 {
            return Ok(());
        }
        self.has_content(out);
        if let Some(layout) = &mut self.layout {
            let is_space = is_space(text);
            if is_space && layout.indented() != Some(false) {
                layout.hold(Space { text: text.to_owned(), unescaped: unescaped.to_vec(), cdata });
                return Ok(());
            }
            if !is_space {
                layout.forbid();
                layout.pass_on(out)?;
            }
            self.release(out)?;
        }
        self.to(out, |w, out| w.characters(text, unescaped, cdata, out))?;
        if let Some(layout) = &mut self.layout {
            layout.text(text.len());
            layout.pass_on(out)?;
        }
        Ok(())
    }

    /// Notes text at the top.
    fn top_text(&mut self, text: &str) {
        let is_text = !is_space(text);
        self.top.any |= !text.is_empty();
        self.top.text |= is_text;
        self.top.after_text |= is_text;
    }

    /// Writes text.
    fn characters(&mut self, text: &str, unescaped: &[Range<usize>], cdata: bool, out: &mut String) -> Result<()> {
        if self.open.is_empty() {
            // Text can also be an item of its own. There is none of zero length (§2).
            if self.top.elements.is_some() && !text.is_empty() {
                return Err(not_an_entity());
            }
            self.top_text(text);
        }
        let write = |writer: &mut Self, text: &str, out: &mut String| {
            if cdata {
                writer.flush(out)?;
                writer.cdata_text(text, out)
            } else if writer.is_raw() {
                writer.flush(out)?;
                writer.raw_text(text, out)
            } else {
                writer.text(text, out)
            }
        };
        let mut end = 0;
        for part in unescaped {
            write(self, text.get(end..part.start).unwrap_or_default(), out)?;
            self.flush(out)?;
            self.unescaped_text(text.get(part.clone()).unwrap_or_default(), out)?;
            end = part.end;
        }
        write(self, text.get(end..).unwrap_or_default(), out)
    }

    /// Takes a comment, or the processing instruction with a target.
    fn other(&mut self, target: Option<&str>, data: &str, out: &mut String) -> Result<()> {
        if self.params.method == Method::Text || self.skipped > 0 {
            return Ok(());
        }
        self.arrange(self.html_like() && target.is_some(), out)?;
        self.before_node(out)?;
        self.to(out, |w, out| w.other_markup(target, data, out))?;
        if let Some(layout) = &mut self.layout {
            layout.grow(NODE + data.len());
            layout.pass_on(out)?;
        }
        Ok(())
    }

    fn other_markup(&self, target: Option<&str>, data: &str, out: &mut String) -> Result<()> {
        let Some(target) = target else {
            out.push_str("<!--");
            self.literal(data, out)?;
            out.push_str("-->");
            return Ok(());
        };
        let is_html = self.params.method == Method::Html;
        out.push_str("<?");
        self.name(target, out)?;
        if is_html && data.contains('>') {
            return Err(Error::new("SERE0015", "'>' in a processing instruction cannot be written as HTML"));
        }
        if !data.is_empty() {
            out.push(' ');
            self.literal(data, out)?;
        }
        out.push_str(if is_html { ">" } else { "?>" });
        Ok(())
    }

    fn attributes(&self, tag: &impl Tag, html: bool, element: &str, out: &mut String) -> Result<()> {
        tag.attributes(&mut |name, value| self.attribute(name, value, html.then_some(element), out))
    }

    /// Writes an attribute; `html` is the name of its element if that belongs to HTML.
    fn attribute(&self, name: &QName, value: &str, html: Option<&str>, out: &mut String) -> Result<()> {
        out.push(' ');
        if let Some(prefix) = name.prefix() {
            self.name(prefix, out)?;
            out.push(':');
            self.literal(name.local_name(), out)?;
        } else {
            self.name(name.local_name(), out)?;
        }
        if let Some(element) = html {
            let name = name.lexical();
            let lower = name.to_ascii_lowercase();
            if self.params.method == Method::Html
                && HTML_BOOLEAN.contains(&lower.as_str())
                && value.eq_ignore_ascii_case(&name)
            {
                return Ok(());
            }
            if !self.is_raw() && self.params.escape_uri_attributes && is_uri_attribute(element, &lower) {
                let value = self.params.normalize_nfc.map_or_else(|| value.to_owned(), |f| f(value));
                // URI escaping takes the place of mapping and normalization.
                out.push_str("=\"");
                self.escaped_value(&escape_uri(&value), out)?;
                out.push('"');
                return Ok(());
            }
        }
        out.push_str("=\"");
        if self.is_raw() {
            self.raw_text(value, out)?;
        } else {
            self.attribute_value(value, out)?;
        }
        out.push('"');
        Ok(())
    }
}

/// Writes a JSON string literal.
fn json_string(s: &str, params: &OutputParams, out: &mut String) -> Result<()> {
    out.push('"');
    json_characters(s, params, out)?;
    out.push('"');
    Ok(())
}

/// Writes the content of a JSON string literal.
fn json_characters(s: &str, params: &OutputParams, out: &mut String) -> Result<()> {
    let max_char = params.max_char()?;
    for run in params.text_runs(s)? {
        match run {
            Run::Mapped(s) => out.push_str(s),
            Run::Text(s) => json_escaped(&s, max_char, out),
        }
    }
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
    Sequence(&'a nimloth_xdm::Sequence),
    Text(&'static str),
    Key(String),
}

fn json_atomic(a: &AtomicValue, params: &OutputParams, out: &mut String) -> Result<()> {
    match a.plain() {
        AtomicValue::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
        a if a.is_numeric() => {
            let is_finite = match a {
                AtomicValue::Double(f) => f.is_finite(),
                AtomicValue::Float(f) => f.is_finite(),
                _ => true,
            };
            if !is_finite {
                return Err(Error::new("SERE0020", "NaN and infinity cannot be serialized as JSON"));
            }
            out.push_str(&a.string_value_cow());
        }
        a => json_string(&a.string_value_cow(), params, out)?,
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
            Item::Atomic(a) => {
                budget.spend(digits_cost(a))?;
                json_atomic(a, params, out)?;
            }
            Item::Node(n) => {
                let node_params = json_node_params(params);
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
                    budget.spend(digits_cost(k))?;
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
///
/// # Errors
///
/// `err:XPDY0130` if the result would be too long.
pub fn indent_json(json: &str, max_length: usize) -> Result<String> {
    let mut out = String::with_capacity(json.len() * 2);
    Indenter::default().push(json, max_length, &mut out)?;
    Ok(out)
}

/// Indents JSON text that comes in parts.
#[derive(Default)]
struct Indenter {
    depth: usize,
    in_string: bool,
    escaped: bool,
    /// Whether the last character opened a map or an array.
    opened: bool,
}

impl Indenter {
    fn newline(&self, out: &mut String) {
        out.push('\n');
        for _ in 0..self.depth {
            out.push_str("  ");
        }
    }

    fn push(&mut self, json: &str, max_length: usize, out: &mut String) -> Result<()> {
        for c in json.chars() {
            if self.in_string {
                out.push(c);
                if self.escaped {
                    self.escaped = false;
                } else if c == '\\' {
                    self.escaped = true;
                } else if c == '"' {
                    self.in_string = false;
                }
                continue;
            }
            let opened = std::mem::replace(&mut self.opened, matches!(c, '{' | '['));
            let closes = matches!(c, '}' | ']');
            if opened && !closes {
                self.depth += 1;
                self.newline(out);
            }
            if closes && !opened {
                self.depth = self.depth.saturating_sub(1);
                self.newline(out);
            }
            out.push(c);
            match c {
                '"' => self.in_string = true,
                ',' => self.newline(out),
                ':' => out.push(' '),
                _ => {}
            }
            if out.len() > max_length {
                return Err(Error::dynamic_limit(format!("indented JSON exceeds the limit of {max_length} bytes")));
            }
        }
        Ok(())
    }
}
