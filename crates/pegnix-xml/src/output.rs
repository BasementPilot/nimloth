//! Serialization of XDM sequences (XSLT and XQuery Serialization 3.1):
//! the `xml`, `xhtml`, `html`, `text`, `json` and `adaptive` output
//! methods with the parameters that apply to string output.
//!
//! Every traversal uses an explicit work list, so arbitrarily deep trees
//! and nested maps or arrays cannot overflow the call stack.

use std::collections::{HashMap, HashSet};

use pegnix_xdm::{AtomicValue, Error, Item, Node, NodeKind, QName, Result, namespaces};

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
        }
    }
}

impl OutputParams {
    /// The highest code point the output encoding can represent, or an
    /// error (`SESU0007`) for encodings Pegnix does not know.
    fn max_char(&self) -> Result<u32> {
        match self.encoding.to_ascii_uppercase().replace('_', "-").as_str() {
            "UTF-8" | "UTF8" | "UTF-16" | "UTF-16LE" | "UTF-16BE" | "UTF-32" => Ok(0x10FFFF),
            "ISO-8859-1" | "LATIN1" | "ISO-LATIN-1" | "L1" => Ok(0xFF),
            "US-ASCII" | "ASCII" => Ok(0x7F),
            other => Err(Error::new("SESU0007", format!("unsupported encoding {other}"))),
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
    params.max_char()?;
    if params.undeclare_prefixes && params.version.as_deref().unwrap_or("1.0") == "1.0" {
        return Err(Error::new("SEPM0010", "undeclare-prefixes requires XML 1.1"));
    }
    match params.method {
        Method::Json => {
            let mut out = String::new();
            match items {
                [] => out.push_str("null"),
                [item] => json_value(item, params, &mut out)?,
                _ => return Err(Error::new("SERE0023", "the JSON output method requires at most one item")),
            }
            if params.indent { indent_json(&out, params.max_length) } else { Ok(out) }
        }
        Method::Adaptive => {
            let separator = params.item_separator.clone().unwrap_or_else(|| "\n".to_owned());
            let parts: Vec<String> = items.iter().map(crate::serialize::serialize_adaptive).collect();
            Ok(parts.join(&separator))
        }
        _ => markup(items, params),
    }
}

/// Sequence normalization (Serialization 3.1 §2) followed by markup or
/// text output.
fn markup(items: &[Item], params: &OutputParams) -> Result<String> {
    // Flatten arrays.
    let mut flat: Vec<Item> = Vec::new();
    let mut work: Vec<Item> = items.iter().rev().cloned().collect();
    while let Some(item) = work.pop() {
        match item {
            Item::Array(a) => work.extend(a.members().iter().rev().flat_map(|m| m.iter().rev().cloned())),
            other => flat.push(other),
        }
    }
    let mut out = String::new();
    let mut writer = Writer::new(params);
    if params.method != Method::Text {
        if params.standalone.is_some() && params.omit_xml_declaration && params.method == Method::Xml {
            return Err(Error::new("SEPM0009", "standalone requires an XML declaration"));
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
    }
    let mut previous_atomic = false;
    for (i, item) in flat.iter().enumerate() {
        if i > 0 {
            if let Some(sep) = &params.item_separator {
                writer.text(sep, &mut out);
            }
        }
        match item {
            Item::Atomic(a) => {
                if previous_atomic && params.item_separator.is_none() {
                    writer.text(" ", &mut out);
                }
                writer.text(&a.string_value(), &mut out);
                previous_atomic = true;
            }
            Item::Node(n) => {
                previous_atomic = false;
                match n.kind() {
                    NodeKind::Attribute => return Err(not_serializable("an attribute node")),
                    NodeKind::Namespace => return Err(not_serializable("a namespace node")),
                    _ => writer.node(n, &mut out)?,
                }
            }
            Item::Map(_) => return Err(not_serializable("a map")),
            Item::Function(_) => return Err(not_serializable("a function item")),
            Item::Array(_) => {}
        }
    }
    Ok(out)
}

const HTML_VOID: [&str; 18] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
    "basefont", "frame", "isindex", "keygen",
];

enum Step {
    Visit(Node, usize),
    Close(String, usize, bool),
    Newline(usize),
}

struct Writer<'a> {
    params: &'a OutputParams,
    max_char: u32,
    doctype_written: bool,
    cdata: HashSet<(Option<String>, String)>,
    suppress: HashSet<(Option<String>, String)>,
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
        }
    }

    fn html_like(&self) -> bool {
        matches!(self.params.method, Method::Html | Method::Xhtml)
    }

    /// Whether `node` is an HTML element for the html/xhtml methods: in no
    /// namespace (html) or in the XHTML namespace.
    fn is_html_element(&self, node: &Node) -> bool {
        let ns = node.name().and_then(|n| n.namespace().map(str::to_owned));
        match self.params.method {
            Method::Html => ns.is_none() || ns.as_deref() == Some(namespaces::XHTML),
            Method::Xhtml => ns.as_deref() == Some(namespaces::XHTML),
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

    fn text(&self, s: &str, out: &mut String) {
        if self.params.method == Method::Text {
            for c in s.chars() {
                if !self.mapped(c, out) {
                    out.push(c);
                }
            }
            return;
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
                c if matches!(u32::from(c), 0x7F..=0x9F) || u32::from(c) > self.max_char => {
                    out.push_str(&format!("&#x{:X};", u32::from(c)));
                }
                c => out.push(c),
            }
        }
    }

    fn raw_text(&self, s: &str, out: &mut String) {
        for c in s.chars() {
            if !self.mapped(c, out) {
                out.push(c);
            }
        }
    }

    fn attribute_value(&self, s: &str, out: &mut String) {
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
                c if u32::from(c) > self.max_char => out.push_str(&format!("&#x{:X};", u32::from(c))),
                c => out.push(c),
            }
        }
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
        let name = node.name().map(|n| n.lexical()).unwrap_or_default();
        let html5 = self.params.method == Method::Html
            && self
                .params
                .html_version
                .as_deref()
                .or(self.params.version.as_deref())
                .is_none_or(|v| v.starts_with('5'));
        match (&self.params.doctype_public, &self.params.doctype_system) {
            (Some(public), Some(system)) => {
                out.push_str(&format!("<!DOCTYPE {name} PUBLIC \"{public}\" \"{system}\">"));
            }
            (None, Some(system)) => out.push_str(&format!("<!DOCTYPE {name} SYSTEM \"{system}\">")),
            (Some(public), None) if self.params.method == Method::Html => {
                out.push_str(&format!("<!DOCTYPE {name} PUBLIC \"{public}\">"));
            }
            _ if html5 && name.eq_ignore_ascii_case("html") => out.push_str("<!DOCTYPE html>"),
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
        if self.html_like()
            && node.name().is_some_and(|n| matches!(n.local_name(), "pre" | "script" | "style" | "textarea"))
        {
            return false;
        }
        children.iter().all(|c| c.kind() != NodeKind::Text || c.string_value().trim().is_empty())
    }

    fn node(&mut self, root: &Node, out: &mut String) -> Result<()> {
        let mut stack = vec![Step::Visit(root.clone(), 0)];
        while let Some(step) = stack.pop() {
            check_length(out, self.params)?;
            let (node, depth) = match step {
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
                Step::Visit(n, d) => (n, d),
            };
            match node.kind() {
                NodeKind::Document => {
                    let children: Vec<Node> = node.children().collect();
                    let indent = self.params.indent && self.params.method != Method::Text;
                    for (i, c) in children.into_iter().enumerate().rev() {
                        let newline = indent && i > 0 && c.kind() != NodeKind::Text;
                        stack.push(Step::Visit(c, depth));
                        if newline {
                            stack.push(Step::Newline(0));
                        }
                    }
                }
                NodeKind::Element => self.element(&node, depth, &mut stack, out),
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
                    if cdata && self.params.method != Method::Text {
                        out.push_str("<![CDATA[");
                        out.push_str(&text.replace("]]>", "]]]]><![CDATA[>"));
                        out.push_str("]]>");
                    } else if raw {
                        self.raw_text(&text, out);
                    } else {
                        self.text(&text, out);
                    }
                }
                NodeKind::Comment if self.params.method != Method::Text => {
                    out.push_str("<!--");
                    out.push_str(&node.string_value());
                    out.push_str("-->");
                }
                NodeKind::ProcessingInstruction if self.params.method != Method::Text => {
                    out.push_str("<?");
                    out.push_str(node.name().map(|n| n.local_name()).unwrap_or(""));
                    let data = node.string_value();
                    if !data.is_empty() {
                        out.push(' ');
                        out.push_str(&data);
                    }
                    out.push_str(if self.params.method == Method::Html { ">" } else { "?>" });
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn element(&mut self, node: &Node, depth: usize, stack: &mut Vec<Step>, out: &mut String) {
        if self.params.method == Method::Text {
            let children: Vec<Node> = node.children().collect();
            stack.extend(children.into_iter().rev().map(|c| Step::Visit(c, depth + 1)));
            return;
        }
        if depth == 0 || node.parent().is_none_or(|p| p.kind() == NodeKind::Document) {
            self.doctype(node, out);
        }
        let name = node.name().map(|n| n.lexical()).unwrap_or_default();
        out.push('<');
        out.push_str(&name);
        let outermost = depth == 0;
        let declarations: Vec<(Option<String>, String)> = if outermost {
            node.in_scope_namespaces().into_iter().filter(|(p, _)| p.as_deref() != Some("xml")).collect()
        } else {
            node.namespace_declarations().into_iter().map(|(p, u)| (p.map(str::to_owned), u.to_owned())).collect()
        };
        for (prefix, uri) in declarations {
            match prefix {
                Some(p) => {
                    out.push_str(" xmlns:");
                    out.push_str(&p);
                }
                None => out.push_str(" xmlns"),
            }
            out.push_str("=\"");
            self.attribute_value(&uri, out);
            out.push('"');
        }
        for attribute in node.attributes() {
            out.push(' ');
            out.push_str(&attribute.name().map(|n| n.lexical()).unwrap_or_default());
            out.push_str("=\"");
            self.attribute_value(&attribute.string_value(), out);
            out.push('"');
        }
        let html = self.is_html_element(node);
        let local = node.name().map(|n| n.local_name().to_ascii_lowercase()).unwrap_or_default();
        let mut children: Vec<Node> = node.children().collect();
        let meta = self.params.include_content_type && html && local == "head";
        if children.is_empty() && !meta {
            if html && HTML_VOID.contains(&local.as_str()) {
                out.push_str(if self.params.method == Method::Html { ">" } else { " />" });
            } else if html || (self.params.method == Method::Xhtml) {
                out.push_str("></");
                out.push_str(&name);
                out.push('>');
            } else {
                out.push_str("/>");
            }
            return;
        }
        out.push('>');
        let indented = self.indentable(node, &children);
        if indented {
            children.retain(|c| c.kind() != NodeKind::Text);
        }
        if meta {
            if indented {
                self.newline(depth + 1, out);
            }
            let media = self.params.media_type.as_deref().unwrap_or("text/html");
            let end = if self.params.method == Method::Html { ">" } else { " />" };
            out.push_str(&format!(
                "<meta http-equiv=\"Content-Type\" content=\"{media}; charset={}\"{end}",
                self.params.encoding
            ));
        }
        stack.push(Step::Close(name, depth, indented && !children.is_empty()));
        for c in children.into_iter().rev() {
            stack.push(Step::Visit(c, depth + 1));
            if indented {
                stack.push(Step::Newline(depth + 1));
            }
        }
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
    match a {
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

fn json_value(root: &Item, params: &OutputParams, out: &mut String) -> Result<()> {
    let mut tasks = vec![JsonTask::Value(root)];
    while let Some(task) = tasks.pop() {
        check_length(out, params)?;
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
                let node_params = OutputParams {
                    method: params.json_node_output_method,
                    omit_xml_declaration: true,
                    indent: false,
                    ..params.clone()
                };
                let text = markup(&[Item::Node(n.clone())], &node_params)?;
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
