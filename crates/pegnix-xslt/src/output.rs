//! Results of transformations and their serialization (§25, §26,
//! `xsl:result-document`).

use std::collections::HashMap;
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::Arc;

use pegnix_functions::{complete_output, output_normalization, read_output_parameters};
use pegnix_xdm::chars::{is_public_id_char, is_xml_whitespace, trim_xml_whitespace};
use pegnix_xdm::node::construct::{TreePart, TreeSink};
use pegnix_xdm::{Error, Item, Node, NodeKind, PegnixCode, QName, Result, Sequence, WorkBudget, uri};
use pegnix_xml::{Method, OutputParams, PartWriter, serialize_sequence, serialize_to_bytes};

use crate::ir::{OutputDefinition, Package, ResultDocument as Instruction, Validation};
use crate::run::tree::Out;
use crate::run::{Cx, Frame, Runtime};
use crate::syntax::boolean;
use crate::tree::expand;

const XHTML: &str = "http://www.w3.org/1999/xhtml";

/// A result of a transformation: the principal one, or one of
/// `xsl:result-document`.
#[derive(Clone, Debug)]
pub struct ResultTree {
    pub(crate) uri: Option<String>,
    pub(crate) value: Sequence,
    pub(crate) format: Format,
    /// Whether it takes the place of the principal result.
    pub(crate) principal: bool,
    /// Whether the instruction has written all of it.
    pub(crate) complete: bool,
    /// Whether it was written to where the caller wants it, and is not here.
    pub(crate) written: bool,
}

/// Opens the place where the result with a URI is to be written (see
/// [`Transformation::write_results`](crate::Transformation::write_results)).
pub type ResultOpener = dyn Fn(Option<&str>) -> io::Result<Box<dyn Write>> + Send + Sync;

/// Where results go while they are constructed.
#[derive(Clone)]
pub(crate) struct Destination {
    pub open: Arc<ResultOpener>,
    /// How many nodes are written at once.
    pub size: usize,
}

impl Destination {
    fn open(&self, uri: Option<&str>) -> Result<Box<dyn Write>> {
        (self.open)(uri).map_err(|e| not_written(uri, &e))
    }
}

fn not_written(uri: Option<&str>, error: &io::Error) -> Error {
    let name = uri.unwrap_or("the principal result");
    Error::pegnix(PegnixCode::Resource, format!("cannot write '{name}': {error}"))
}

/// Writes a result in parts.
struct Sink {
    rt: Rc<Runtime>,
    destination: Destination,
    uri: Option<String>,
    format: Format,
    writer: Option<PartWriter>,
    out: Option<Box<dyn Write>>,
}

impl Sink {
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        if self.out.is_none() {
            self.rt.check_unread(self.uri.as_deref())?;
            self.out = Some(self.destination.open(self.uri.as_deref())?);
        }
        match &mut self.out {
            Some(out) => out.write_all(bytes).map_err(|e| not_written(self.uri.as_deref(), &e)),
            None => Ok(()),
        }
    }
}

impl TreeSink for Sink {
    fn accepts(&mut self, first: Option<(&QName, bool)>) -> Option<bool> {
        let method = match (self.format.method, first) {
            (Some(method), _) => method,
            (None, Some((name, true))) => method_for(name, self.format.old),
            (None, Some((_, false))) => Method::Xml,
            (None, None) => return None,
        };
        if self.format.check().is_err() {
            return Some(false);
        }
        // Errors are raised when the result is serialized as a whole.
        self.writer = PartWriter::new(self.format.complete_with(method)).ok().flatten();
        Some(self.writer.is_some())
    }

    fn divides_text(&self) -> bool {
        self.writer.as_ref().is_some_and(PartWriter::divides_text)
    }

    fn write(&mut self, part: &TreePart) -> Result<()> {
        let Some(writer) = &mut self.writer else { return Ok(()) };
        let bytes = writer.write(part, self.rt.budget())?;
        self.put(&bytes)
    }

    fn finish(&mut self) -> Result<()> {
        let Some(writer) = self.writer.take() else { return Ok(()) };
        let bytes = writer.finish()?;
        self.put(&bytes)?;
        match &mut self.out {
            Some(out) => out.flush().map_err(|e| not_written(self.uri.as_deref(), &e)),
            None => Ok(()),
        }
    }
}

impl ResultTree {
    /// The absolute URI, if one is known.
    pub fn uri(&self) -> Option<&str> {
        self.uri.as_deref()
    }

    /// Whether it was written to where
    /// [`Transformation::write_results`](crate::Transformation::write_results)
    /// says. The value is empty then.
    pub fn is_written(&self) -> bool {
        self.written
    }

    /// Writes the result if it is not yet.
    pub(crate) fn write_to(&mut self, destination: &Destination, rt: &Runtime) -> Result<()> {
        if self.written {
            return Ok(());
        }
        rt.check_unread(self.uri.as_deref())?;
        let bytes = self.to_bytes()?;
        let uri = self.uri.as_deref();
        let mut out = destination.open(uri)?;
        out.write_all(&bytes).and_then(|()| out.flush()).map_err(|e| not_written(uri, &e))?;
        self.written = true;
        self.value = Sequence::empty();
        Ok(())
    }

    fn check(&self) -> Result<()> {
        if self.written {
            return Err(Error::pegnix(PegnixCode::InvalidArgument, "the result was written and is not in memory"));
        }
        self.format.check()
    }

    /// The value: a document node, or what the stylesheet yielded if
    /// `build-tree` is `no`.
    pub fn value(&self) -> &Sequence {
        &self.value
    }

    /// The document node, if there is one.
    pub fn document(&self) -> Option<&Node> {
        match self.value.as_slice() {
            [Item::Node(node)] if node.kind() == NodeKind::Document => Some(node),
            _ => None,
        }
    }

    /// The parameters for serializing the result.
    pub fn output_params(&self) -> OutputParams {
        self.format.complete(&self.value)
    }

    /// The serialized result as text, without byte order mark.
    ///
    /// # Errors
    ///
    /// Serialization errors such as `SENR0001`.
    pub fn serialize(&self) -> Result<String> {
        self.check()?;
        serialize_sequence(self.value.as_slice(), &self.output_params())
    }

    /// The serialized result in its encoding.
    ///
    /// # Errors
    ///
    /// Serialization errors such as `SESU0007` for unknown encodings.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.check()?;
        serialize_to_bytes(self.value.as_slice(), &self.output_params())
    }
}

/// Serialization parameters where some may still be missing.
#[derive(Clone, Debug, Default)]
pub(crate) struct Format {
    params: OutputParams,
    method: Option<Method>,
    /// A method that is not one of the standard ones.
    unknown_method: Option<String>,
    indent: Option<bool>,
    build_tree: Option<bool>,
    /// Whether the stylesheet is one of XSLT 1.0.
    old: bool,
}

/// Serialization parameters that replace those of the stylesheet.
#[derive(Clone, Debug)]
pub(crate) struct OutputChange {
    pub params: OutputParams,
    /// The parameters that count.
    pub names: Vec<String>,
}

impl Default for OutputChange {
    fn default() -> Self {
        Self { params: Format::new().params, names: Vec::new() }
    }
}

/// The method for a result where none is given (§26): that for HTML if the
/// first element is `html`.
/// For stylesheets of XSLT 1.0, XHTML is no method of its own.
fn default_method(value: &Sequence, old: bool) -> Method {
    let nodes: Vec<Node> = value
        .iter()
        .filter_map(Item::as_node)
        .flat_map(|n| if n.kind() == NodeKind::Document { n.children().collect() } else { vec![n.clone()] })
        .collect();
    for node in nodes {
        match node.kind() {
            NodeKind::Text if !node.string_value().chars().all(is_xml_whitespace) => return Method::Xml,
            NodeKind::Element => {
                let Some(name) = node.name() else { return Method::Xml };
                return method_for(name, old);
            }
            _ => {}
        }
    }
    Method::Xml
}

/// The method for a result whose first element has this name.
fn method_for(name: &QName, old: bool) -> Method {
    match name.namespace() {
        None if name.local_name().eq_ignore_ascii_case("html") => Method::Html,
        Some(XHTML) if name.local_name() == "html" && !old => Method::Xhtml,
        _ => Method::Xml,
    }
}

/// Expands the names in an attribute; with `true`, names without prefix
/// are in the default namespace.
type Names<'a> = dyn Fn(&str, bool) -> Result<Vec<QName>> + 'a;

impl Format {
    fn new() -> Self {
        let mut params = OutputParams { omit_xml_declaration: false, ..OutputParams::default() };
        complete_output(&mut params);
        Self { params, ..Self::default() }
    }

    /// Whether the result becomes a tree.
    pub fn builds_tree(&self) -> bool {
        self.build_tree.unwrap_or(!matches!(self.method, Some(Method::Json | Method::Adaptive)))
    }

    /// Where the content of a result is written. With a separator the items
    /// are needed first.
    pub fn out(&self, builds_tree: bool, uri: Option<&str>) -> Out {
        if builds_tree && self.params.item_separator.is_none() { Out::result(uri) } else { Out::items() }
    }

    /// The content of a result: sequence normalization (Serialization 3.1
    /// §2) if it becomes a tree.
    pub fn finish(&self, out: Out, builds_tree: bool, uri: Option<&str>, budget: &WorkBudget) -> Result<Sequence> {
        let separator = match &self.params.item_separator {
            Some(separator) if builds_tree => separator,
            _ => return out.finish(),
        };
        let mut tree = Out::result(uri);
        let mut open: Vec<Item> = out.finish()?.iter().rev().cloned().collect();
        let mut first = true;
        while let Some(item) = open.pop() {
            budget.spend(1)?;
            if let Item::Array(array) = &item {
                open.extend(array.members().iter().rev().flat_map(|m| m.iter().rev().cloned()));
                continue;
            }
            if !first {
                tree.text(separator, None)?;
            }
            first = false;
            tree.item(&item, budget)?;
        }
        tree.finish()
    }

    fn change(&mut self, change: &OutputChange) {
        let (p, new) = (&mut self.params, change.params.clone());
        for name in &change.names {
            match name.as_str() {
                "method" => {
                    self.method = Some(new.method);
                    self.unknown_method = None;
                }
                "json-node-output-method" => p.json_node_output_method = new.json_node_output_method,
                "allow-duplicate-names" => p.allow_duplicate_names = new.allow_duplicate_names,
                "byte-order-mark" => p.byte_order_mark = new.byte_order_mark,
                "cdata-section-elements" => p.cdata_section_elements.extend(new.cdata_section_elements.iter().cloned()),
                "suppress-indentation" => p.suppress_indentation.extend(new.suppress_indentation.iter().cloned()),
                "doctype-public" => p.doctype_public.clone_from(&new.doctype_public),
                "doctype-system" => p.doctype_system.clone_from(&new.doctype_system),
                "encoding" => p.encoding.clone_from(&new.encoding),
                "escape-uri-attributes" => p.escape_uri_attributes = new.escape_uri_attributes,
                "html-version" => p.html_version.clone_from(&new.html_version),
                "include-content-type" => p.include_content_type = new.include_content_type,
                "indent" => self.indent = Some(new.indent),
                "item-separator" => p.item_separator.clone_from(&new.item_separator),
                "media-type" => p.media_type.clone_from(&new.media_type),
                "normalization-form" => p.normalization = new.normalization,
                "omit-xml-declaration" => p.omit_xml_declaration = new.omit_xml_declaration,
                "standalone" => p.standalone = new.standalone,
                "undeclare-prefixes" => p.undeclare_prefixes = new.undeclare_prefixes,
                "use-character-maps" => {
                    p.character_map.extend(new.character_map.iter().map(|(c, s)| (*c, s.clone())));
                }
                "version" => p.version.clone_from(&new.version),
                _ => {}
            }
        }
    }

    fn check(&self) -> Result<()> {
        match &self.unknown_method {
            Some(method) => Err(Error::unsupported(format!("the output method {method}"))),
            None => Ok(()),
        }
    }

    fn complete(&self, value: &Sequence) -> OutputParams {
        self.complete_with(self.method.unwrap_or_else(|| default_method(value, self.old)))
    }

    fn complete_with(&self, method: Method) -> OutputParams {
        let mut params = self.params.clone();
        params.method = method;
        params.indent = self.indent.unwrap_or(matches!(params.method, Method::Html | Method::Xhtml));
        if self.builds_tree() {
            params.item_separator = None;
        }
        params
    }

    /// Applies an attribute of `xsl:output` or `xsl:result-document`.
    fn set(&mut self, name: &str, value: &str, names: &Names<'_>) -> Result<()> {
        let invalid = || Error::new("SEPM0016", format!("'{value}' is not permitted for {name}"));
        let flag = || boolean(value).ok_or_else(invalid);
        let word = trim_xml_whitespace(value);
        let p = &mut self.params;
        match name {
            "method" => match Method::from_name(word) {
                Some(method) => self.method = Some(method),
                None if word.contains([':', '{']) => {
                    self.unknown_method = names(word, false)?.first().map(QName::eqname);
                }
                None => return Err(Error::new("XTSE1570", format!("there is no output method '{word}'"))),
            },
            "json-node-output-method" => {
                p.json_node_output_method = Method::from_name(word)
                    .filter(|m| !matches!(m, Method::Json | Method::Adaptive))
                    .ok_or_else(invalid)?;
            }
            "allow-duplicate-names" => p.allow_duplicate_names = flag()?,
            "build-tree" => self.build_tree = Some(flag()?),
            "byte-order-mark" => p.byte_order_mark = Some(flag()?),
            "cdata-section-elements" => p.cdata_section_elements.extend(names(value, true)?),
            "suppress-indentation" => p.suppress_indentation.extend(names(value, true)?),
            "doctype-public" if !value.chars().all(is_public_id_char) => return Err(invalid()),
            "doctype-public" => p.doctype_public = Some(value.to_owned()).filter(|v| !v.is_empty()),
            "doctype-system" => p.doctype_system = Some(value.to_owned()).filter(|v| !v.is_empty()),
            "encoding" => p.encoding = word.to_owned(),
            "escape-uri-attributes" => p.escape_uri_attributes = flag()?,
            "html-version" => {
                if !crate::syntax::permits("decimal", word) {
                    return Err(invalid());
                }
                p.html_version = Some(word.to_owned());
            }
            "include-content-type" => p.include_content_type = flag()?,
            "indent" => self.indent = Some(flag()?),
            "item-separator" => p.item_separator = Some(value.to_owned()).filter(|v| v != "#absent"),
            "media-type" => p.media_type = Some(word.to_owned()),
            "normalization-form" => p.normalization = output_normalization(word)?,
            "omit-xml-declaration" => p.omit_xml_declaration = flag()?,
            "standalone" => p.standalone = if word == "omit" { None } else { Some(flag()?) },
            "undeclare-prefixes" => p.undeclare_prefixes = flag()?,
            "version" => p.version = Some(word.to_owned()),
            _ => {}
        }
        Ok(())
    }

    /// Applies a parameter document, whose values count more than others.
    fn apply_document(&mut self, element: &Node) -> Result<()> {
        let cdata = std::mem::take(&mut self.params.cdata_section_elements);
        let suppressed = std::mem::take(&mut self.params.suppress_indentation);
        let given = read_output_parameters(element, &mut self.params)?;
        self.params.cdata_section_elements.extend(cdata);
        self.params.suppress_indentation.extend(suppressed);
        if given.iter().any(|g| g == "method") {
            self.method = Some(self.params.method);
            self.unknown_method = None;
        }
        if given.iter().any(|g| g == "indent") {
            self.indent = Some(self.params.indent);
        }
        Ok(())
    }
}

/// Adds the characters of a map, after those of the maps it uses.
fn add_map(package: &Package, name: &QName, out: &mut HashMap<char, String>) {
    // The compiler has checked that no map uses itself.
    if let Some((used, characters)) = package.character_maps.get(name) {
        for name in used {
            add_map(package, name, out);
        }
        out.extend(characters.iter().cloned());
    }
}

impl Runtime {
    /// The format with what the caller of the transformation wants.
    pub fn adapted(&self, mut format: Format, principal: bool) -> Format {
        if let (true, Some(change)) = (principal, &self.output_change) {
            format.change(change);
        }
        if self.build_trees.is_some() {
            format.build_tree = self.build_trees;
        }
        format.params.default_html_version.clone_from(&self.html_version);
        format
    }

    /// The parameters in an output definition of a package.
    pub fn format_of(&self, package: usize, name: Option<&QName>) -> Result<Format> {
        let mut format = Format::new();
        let Some(package) = self.program.packages.get(package) else { return Ok(format) };
        format.old = package.old;
        match (package.outputs.get(&name.cloned()), name) {
            (Some(definition), _) => self.apply_definition(package, definition, &mut format)?,
            (None, Some(name)) => {
                let message = format!("there is no output definition '{}'", name.lexical());
                return Err(Error::new("XTDE1460", message));
            }
            (None, None) => {}
        }
        Ok(format)
    }

    fn apply_definition(&self, package: &Package, definition: &OutputDefinition, format: &mut Format) -> Result<()> {
        // The names are EQNames.
        let names = |value: &str, _: bool| -> Result<Vec<QName>> {
            value.split_ascii_whitespace().map(|n| expand(n, "SEPM0016", &|_| None)).collect()
        };
        for (name, value) in &definition.parameters {
            format.set(name, value, &names)?;
        }
        for name in &definition.character_maps {
            add_map(package, name, &mut format.params.character_map);
        }
        if let Some(href) = definition.parameters.get("parameter-document") {
            self.parameter_document(href, definition.base.as_deref(), format)?;
        }
        Ok(())
    }

    fn parameter_document(&self, href: &str, base: Option<&str>, format: &mut Format) -> Result<()> {
        let href = trim_xml_whitespace(href);
        let absolute = match base {
            Some(base) if !uri::is_absolute(href) => uri::resolve(base, href).unwrap_or_else(|| href.to_owned()),
            _ => href.to_owned(),
        };
        let resources = &self.xpath.resources;
        if resources.document(&absolute).is_none() && !matches!(resources.bytes(&absolute), Some(Ok(_))) {
            // §26: a document that cannot be found may be ignored.
            self.warn(format!("the parameter document '{href}' cannot be found"));
            return Ok(());
        }
        let document = crate::loader::read_document(resources, &absolute, self.budget())?;
        match crate::loader::document_element(&document) {
            Some(element) => format.apply_document(&element),
            None => Ok(()),
        }
    }

    /// The parameters of an `xsl:result-document`.
    fn format_for(self: &Rc<Self>, i: &Instruction, cx: &Cx, frame: &Frame) -> Result<Format> {
        let resolve = |prefix: &str| match prefix {
            "xml" => Some(pegnix_xdm::namespaces::XML.to_owned()),
            _ => i.namespaces.get(prefix).filter(|u| !u.is_empty()).cloned(),
        };
        let name = match self.optional_avt(&i.format, cx, frame)? {
            Some(name) => Some(expand(&name, "XTDE1460", &resolve)?),
            None => None,
        };
        let mut format = self.format_of(i.package, name.as_ref())?;
        // Only the implicit result of XSLT 1.0 has no method for XHTML (§26).
        format.old = false;
        let names = |value: &str, default: bool| -> Result<Vec<QName>> {
            value
                .split_ascii_whitespace()
                .map(|token| {
                    // A prefix without a namespace has a code of its own (§5.1.1).
                    let undeclared =
                        token.split_once(':').filter(|(p, _)| pegnix_xdm::chars::is_ncname(p) && resolve(p).is_none());
                    let name = expand(token, if undeclared.is_some() { "XTDE0290" } else { "SEPM0016" }, &resolve)?;
                    let applies = default && name.namespace().is_none() && !token.starts_with("Q{");
                    Ok(match i.namespaces.get("").filter(|u| applies && !u.is_empty()) {
                        Some(uri) => QName::new(Some(uri), name.local_name()),
                        None => name,
                    })
                })
                .collect()
        };
        let mut document = None;
        for (name, value) in &i.parameters {
            let value = self.avt(value, cx, frame)?;
            if **name == *"parameter-document" {
                document = Some(value);
            } else {
                format.set(name, &value, &names)?;
            }
        }
        if let Some(package) = self.program.packages.get(i.package) {
            for name in i.character_maps.iter().flatten() {
                add_map(package, name, &mut format.params.character_map);
            }
        }
        if let Some(href) = document {
            self.parameter_document(&href, i.base.as_deref(), &mut format)?;
        }
        Ok(format)
    }

    /// Lets a result be written while it is constructed, if the caller wants
    /// that and it is possible.
    pub(crate) fn write_in_parts(self: &Rc<Self>, out: &mut Out, uri: Option<&str>, format: &Format) {
        if let (Out::Tree(tree), Some(destination)) = (out, &self.destination) {
            let sink = Sink {
                rt: Rc::clone(self),
                destination: destination.clone(),
                uri: uri.map(str::to_owned),
                format: format.clone(),
                writer: None,
                out: None,
            };
            tree.write_to(Box::new(sink), destination.size);
        }
    }

    /// `xsl:result-document` (§25.1)
    #[inline(never)]
    pub(crate) fn result_document(self: &Rc<Self>, i: &Instruction, cx: &Cx, frame: &mut Frame) -> Result<()> {
        if cx.dynamic.temporary {
            return Err(Error::new("XTDE1480", "xsl:result-document is evaluated while a temporary tree is written"));
        }
        let format = self.format_for(i, cx, frame)?;
        let href = self.optional_avt(&i.href, cx, frame)?.unwrap_or_else(|| Arc::from(""));
        let href = trim_xml_whitespace(&href);
        if !uri::is_valid_reference(href) {
            return Err(Error::new("FODC0005", format!("'{href}' is not a URI reference")));
        }
        let uri = match &self.output_base {
            _ if uri::is_absolute(href) => Some(href.to_owned()),
            Some(base) if href.is_empty() => Some(base.clone()),
            Some(base) => Some(uri::resolve(base, href).unwrap_or_else(|| href.to_owned())),
            None if href.is_empty() => None,
            None => Some(href.to_owned()),
        };
        let principal = uri == self.output_base;
        self.check_uri(uri.as_deref())?;
        // The place is taken before the content is known.
        let place = self.results.borrow().len();
        let format = self.adapted(format, principal);
        let builds_tree = format.builds_tree();
        let tree = ResultTree {
            uri: uri.clone(),
            value: Sequence::empty(),
            format: format.clone(),
            principal,
            complete: false,
            written: false,
        };
        self.results.borrow_mut().push(tree);
        let output_uri = uri.as_deref().map(Rc::from);
        let cx = cx.with(|d| d.output_uri = output_uri);
        let mut own = format.out(builds_tree, uri.as_deref());
        // What was written cannot be undone by xsl:try, and validation needs all
        // of it.
        if self.attempts.get() == 0 && matches!(i.validate.how, Validation::Strip | Validation::Preserve) {
            self.write_in_parts(&mut own, uri.as_deref(), &format);
        }
        self.exec(&i.body, &cx, frame, &mut own)?;
        let written = matches!(&own, Out::Tree(tree) if tree.is_written());
        let mut value = format.finish(own, builds_tree, uri.as_deref(), self.budget())?;
        if let ([Item::Node(node)], true) = (value.as_slice(), builds_tree) {
            value = Sequence::one(Item::Node(self.validate(node, &i.validate)?));
        }
        if let Some(tree) = self.results.borrow_mut().get_mut(place) {
            tree.value = value;
            tree.complete = true;
            tree.written = written;
            if let Some(destination) = &self.destination {
                tree.write_to(destination, self)?;
            }
        }
        Ok(())
    }

    fn check_uri(&self, uri: Option<&str>) -> Result<()> {
        if self.results.borrow().iter().any(|r| r.uri.as_deref() == uri) {
            let name = uri.unwrap_or("the principal result");
            return Err(Error::new("XTDE1490", format!("there are two results with the URI '{name}'")));
        }
        self.check_unread(uri)
    }

    /// A document that was read, perhaps not up to its end, stays as it is.
    fn check_unread(&self, uri: Option<&str>) -> Result<()> {
        match uri.is_some_and(|uri| self.read.borrow().contains(uri)) {
            true => Err(Error::new("XTDE1500", "a document that was read cannot be written")),
            false => Ok(()),
        }
    }
}
