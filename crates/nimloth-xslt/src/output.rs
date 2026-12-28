//! Results of transformations and their serialization (§25, §26,
//! `xsl:result-document`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::{FileKey, complete_output, file_keys, output_normalization, read_output_parameters};
use nimloth_xdm::chars::{is_public_id_char, is_xml_whitespace, trim_xml_whitespace};
use nimloth_xdm::node::construct::{Markup, TreePart, TreeSink};
use nimloth_xdm::{AtomicValue, Error, Item, NimlothCode, Node, NodeKind, QName, Result, Sequence, WorkBudget, uri};
use nimloth_xml::{ItemWriter, Method, OutputParams, PartWriter, serialize_sequence, serialize_to_bytes};
use nimloth_xpath::PartSink;

use crate::ir::{OutputDefinition, Package, ResultDocument as Instruction, Validation};
use crate::loader::is_limit;
use crate::run::exec::{duplicate_key, not_a_map};
use crate::run::tree::{Out, Tree, XSLT_RESULT};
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
    /// The serialized result, if the caller wants nothing else.
    pub(crate) text: Option<Arc<String>>,
}

/// Opens the place where the result with a URI is to be written (see
/// [`Transformation::write_results`](crate::Transformation::write_results)).
pub type ResultOpener = dyn Fn(Option<&str>) -> io::Result<Box<dyn Write>> + Send + Sync;

/// Where results go while they are constructed.
#[derive(Clone)]
pub(crate) struct Destination {
    pub target: Target,
    /// How many nodes are written at once.
    pub size: usize,
}

/// A serialized result and its method.
type Text = (String, Method);

#[derive(Clone)]
pub(crate) enum Target {
    /// What the function opens for their URIs.
    Open(Arc<ResultOpener>),
    /// The texts of those that were written in parts, with their methods.
    Text(Rc<RefCell<HashMap<Option<String>, Text>>>),
}

fn open(opener: &ResultOpener, uri: Option<&str>) -> Result<Box<dyn Write>> {
    opener(uri).map_err(|e| not_written(uri, &e))
}

fn not_written(uri: Option<&str>, error: &io::Error) -> Error {
    // The function that opens results can say itself what is wrong.
    if let Some(own) = error.get_ref().and_then(|inner| inner.downcast_ref::<Error>()) {
        return own.clone();
    }
    let name = uri.unwrap_or("the principal result");
    Error::nimloth(NimlothCode::Resource, format!("cannot write '{name}': {error}"))
}

/// Where a result goes, opened when there is something to write.
struct Place {
    rt: Rc<Runtime>,
    destination: Destination,
    uri: Option<String>,
    out: Option<Box<dyn Write>>,
    /// What was written if only the text is wanted, and the method.
    text: Option<Text>,
}

impl Place {
    /// Writes what the writer has.
    fn take(&mut self, writer: &mut PartWriter) -> Result<()> {
        if let Target::Open(_) = self.destination.target {
            return self.put(&writer.take_bytes()?);
        }
        let part = writer.take_text()?;
        self.text.get_or_insert_with(|| (String::new(), writer.method())).0.push_str(&part);
        Ok(())
    }

    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        if let (None, Target::Open(opener)) = (&self.out, &self.destination.target) {
            self.rt.check_unread(self.uri.as_deref())?;
            self.rt.opened.borrow_mut().extend(self.uri.clone());
            self.out = Some(open(&**opener, self.uri.as_deref())?);
        }
        match &mut self.out {
            Some(out) => out.write_all(bytes).map_err(|e| not_written(self.uri.as_deref(), &e)),
            None => Ok(()),
        }
    }

    fn finish(&mut self) -> Result<()> {
        if let (Some(text), Target::Text(texts)) = (self.text.take(), &self.destination.target) {
            // Not before: after an error, another one can be constructed for the same URI.
            texts.borrow_mut().insert(self.uri.clone(), text);
        }
        match &mut self.out {
            Some(out) => out.flush().map_err(|e| not_written(self.uri.as_deref(), &e)),
            None => Ok(()),
        }
    }
}

/// Writes a tree in parts.
struct Sink {
    place: Place,
    format: Format,
    writer: Option<PartWriter>,
}

/// What becomes of the items of a result.
enum Items {
    /// The method is not known before the first element.
    Waiting(Vec<Item>, Box<Format>),
    Written(Place, Box<ItemWriter>),
    /// They become a tree, with a separator between them.
    Tree(Box<Tree>, String),
}

/// A result that is a sequence, or is made of one, and is written while it is
/// constructed.
pub(crate) struct ItemFlow {
    rt: Rc<Runtime>,
    items: Items,
    /// How many parts came since something was written.
    parts: usize,
    size: usize,
    empty: bool,
    /// Where the items will go once the method is known.
    place: Option<Place>,
}

/// How many bytes count as one node for the size of parts.
const BYTES_PER_NODE: usize = 64;

impl ItemFlow {
    pub fn is_empty(&self) -> bool {
        self.empty
    }

    /// Whether the parts of a map or an array can come one by one, as the next
    /// item.
    pub fn takes_parts(&self) -> bool {
        matches!(&self.items, Items::Written(_, writer) if writer.takes_parts())
    }

    /// Whether the entries of a map are expected.
    pub fn in_map(&self) -> bool {
        matches!(&self.items, Items::Written(_, writer) if writer.in_map())
    }

    /// The next item; for an open map, a map with entries for it.
    pub fn item(&mut self, item: &Item) -> Result<()> {
        self.empty = false;
        if self.in_map() {
            return self.entries(item);
        }
        let budget = self.rt.budget();
        match &mut self.items {
            Items::Waiting(items, format) => {
                items.push(item.clone());
                self.rt.xpath.limits.check_sequence_length(items.len())?;
                // Errors are raised when the result is serialized as a whole.
                // It is in memory then.
                if self.place.is_none() {
                    return Ok(());
                }
                let Some(method) = method_of(std::slice::from_ref(item), format.old) else { return Ok(()) };
                let writer = ItemWriter::new(format.complete_with(method));
                let (Some(place), Ok(writer)) = (self.place.take(), writer) else { return Ok(()) };
                let items = std::mem::take(items);
                self.items = Items::Written(place, Box::new(writer));
                items.iter().try_for_each(|item| self.item(item))
            }
            Items::Written(_, writer) => {
                writer.item(item, budget)?;
                self.step()
            }
            Items::Tree(tree, separator) => {
                let mut open = vec![item.clone()];
                while let Some(item) = open.pop() {
                    budget.spend(1)?;
                    if let Item::Array(array) = &item {
                        open.extend(array.members().iter().rev().flat_map(|m| m.iter().rev().cloned()));
                        continue;
                    }
                    if std::mem::replace(&mut self.parts, 1) > 0 {
                        tree.text(separator)?;
                    }
                    tree.item(&item, budget)?;
                }
                Ok(())
            }
        }
    }

    #[inline(never)]
    fn entries(&mut self, item: &Item) -> Result<()> {
        let Item::Map(map) = item else { return Err(not_a_map(item)) };
        for (key, value) in map.entries() {
            self.start_entry(key)?;
            value.iter().try_for_each(|item| self.item(item))?;
            self.end()?;
        }
        Ok(())
    }

    /// Starts an entry of the map that is open.
    pub fn start_entry(&mut self, key: &AtomicValue) -> Result<()> {
        if PartSink::key(self, key)? { Ok(()) } else { Err(duplicate_key(key)) }
    }

    fn writer(&mut self) -> Result<&mut ItemWriter> {
        self.empty = false;
        match &mut self.items {
            Items::Written(_, writer) => Ok(writer),
            _ => Err(Error::nimloth(NimlothCode::InvalidArgument, "the result does not come in parts of items")),
        }
    }

    /// Writes what is there, if that is enough.
    fn step(&mut self) -> Result<()> {
        self.rt.budget().spend(1)?;
        self.parts += 1;
        if let Items::Written(place, writer) = &mut self.items {
            if self.parts + writer.waiting() / BYTES_PER_NODE >= self.size {
                self.parts = 0;
                place.put(&writer.take()?)?;
            }
        }
        Ok(())
    }

    /// The value, and whether it was written and is empty for that reason.
    pub fn finish(self) -> Result<(Sequence, bool)> {
        match self.items {
            Items::Waiting(items, _) => Ok((Sequence::from_vec(items), false)),
            Items::Written(..) if self.empty => Ok((Sequence::empty(), false)),
            Items::Written(mut place, writer) => {
                place.put(&writer.finish()?)?;
                place.finish()?;
                Ok((Sequence::empty(), true))
            }
            Items::Tree(tree, _) => finished(*tree),
        }
    }
}

/// The document of a tree, and whether its content was written.
fn finished(mut tree: Tree) -> Result<(Sequence, bool)> {
    let root = tree.complete()?;
    Ok((Sequence::one(Item::Node(root)), tree.is_written()))
}

impl PartSink for ItemFlow {
    fn takes_parts(&self) -> bool {
        self.takes_parts()
    }

    fn item(&mut self, item: Item) -> Result<()> {
        self.rt.settle()?;
        self.item(&item)
    }

    fn start_map(&mut self) -> Result<()> {
        self.writer()?.start_map()?;
        self.step()
    }

    fn key(&mut self, key: &AtomicValue) -> Result<bool> {
        let is_new = self.writer()?.key(key)?;
        self.step()?;
        Ok(is_new)
    }

    fn start_array(&mut self, sequences: bool) -> Result<()> {
        self.writer()?.start_array(sequences)?;
        self.step()
    }

    fn member(&mut self) -> Result<()> {
        self.writer()?.member()?;
        self.step()
    }

    fn end(&mut self) -> Result<()> {
        self.writer()?.end()?;
        self.step()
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
        writer.part(part, self.place.rt.budget())?;
        self.place.take(writer)
    }

    fn takes_markup(&self) -> bool {
        self.divides_text()
    }

    fn markup(&mut self, markup: &Markup<'_>) -> Result<()> {
        let Some(writer) = &mut self.writer else { return Ok(()) };
        self.place.rt.budget().spend(1)?;
        writer.markup(markup)?;
        if writer.waiting() < self.place.destination.size.saturating_mul(BYTES_PER_NODE) {
            return Ok(());
        }
        self.place.take(writer)
    }

    fn finish(&mut self) -> Result<()> {
        let Some(mut writer) = self.writer.take() else { return Ok(()) };
        writer.end()?;
        self.place.take(&mut writer)?;
        self.place.finish()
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
        let opener = match &destination.target {
            Target::Text(texts) => return self.become_text(texts.borrow_mut().remove(&self.uri)),
            Target::Open(_) if self.written => return Ok(()),
            Target::Open(opener) => opener,
        };
        rt.check_unread(self.uri.as_deref())?;
        let bytes = self.to_bytes()?;
        let uri = self.uri.as_deref();
        let mut out = open(&**opener, uri)?;
        out.write_all(&bytes).and_then(|()| out.flush()).map_err(|e| not_written(uri, &e))?;
        self.written = true;
        self.value = Sequence::empty();
        Ok(())
    }

    /// Keeps the result as text only; `written` is that, if it is there already.
    fn become_text(&mut self, written: Option<Text>) -> Result<()> {
        if self.text.is_some() {
            return Ok(());
        }
        let (text, method) = match written {
            Some(written) if self.written => written,
            _ => (self.serialize()?, self.output_params().method),
        };
        self.text = Some(Arc::new(text));
        self.format.method = Some(method);
        self.written = false;
        self.value = Sequence::empty();
        Ok(())
    }

    fn check(&self) -> Result<()> {
        if self.written {
            return Err(Error::nimloth(NimlothCode::InvalidArgument, "the result was written and is not in memory"));
        }
        self.format.check()
    }

    /// The value: a document node, or what the stylesheet yielded if
    /// `build-tree` is `no`. It is empty after
    /// [`Transformation::text_results`](crate::Transformation::text_results).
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
        if let Some(text) = &self.text {
            return Ok(String::clone(text));
        }
        self.check()?;
        serialize_sequence(self.value.as_slice(), &self.output_params())
    }

    /// The serialized result in its encoding.
    ///
    /// # Errors
    ///
    /// Serialization errors such as `SESU0007` for unknown encodings.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if let Some(text) = &self.text {
            return self.output_params().encode(text);
        }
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
    method_of(value.as_slice(), old).unwrap_or(Method::Xml)
}

/// The same, or `None` if it depends on what follows.
fn method_of(items: &[Item], old: bool) -> Option<Method> {
    for item in items.iter().filter_map(Item::as_node) {
        let is_document = item.kind() == NodeKind::Document;
        for node in
            std::iter::once(item.clone()).filter(|_| !is_document).chain(item.children().filter(|_| is_document))
        {
            match node.kind() {
                NodeKind::Text if !node.string_value().chars().all(is_xml_whitespace) => return Some(Method::Xml),
                NodeKind::Element => return Some(node.name().map_or(Method::Xml, |name| method_for(name, old))),
                _ => {}
            }
        }
    }
    None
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
        let mut params = OutputParams::default().omit_xml_declaration(false);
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
    /// §2) if it becomes a tree. Also returns whether it was already written.
    pub fn finish(
        &self,
        out: Out,
        builds_tree: bool,
        uri: Option<&str>,
        budget: &WorkBudget,
    ) -> Result<(Sequence, bool)> {
        let out = match out {
            Out::Tree(tree) => return finished(*tree),
            Out::Parts(flow) => return flow.finish(),
            items @ (Out::Items(_) | Out::Held(_)) => items,
        };
        let separator = match &self.params.item_separator {
            Some(separator) if builds_tree => separator,
            _ => return Ok((out.finish()?, false)),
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
        Ok((tree.finish()?, false))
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
                Some(method) => {
                    self.method = Some(method);
                    self.unknown_method = None;
                }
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
    // From the last to the first: what is there already counts, and seeing a map again changes nothing.
    let mut found: HashMap<char, &String> = HashMap::new();
    let mut seen = HashSet::new();
    let mut open = vec![name];
    while let Some(name) = open.pop() {
        if !seen.insert(name) {
            continue;
        }
        if let Some((used, characters)) = package.character_maps.get(name) {
            for (character, string) in characters.iter().rev() {
                found.entry(*character).or_insert(string);
            }
            open.extend(used);
        }
    }
    out.extend(found.into_iter().map(|(character, string)| (character, string.clone())));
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
        format.params.max_length = self.xpath.limits.max_string_length;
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
        // One that is not well-formed is a serialization error, and there is none for this alone.
        let document = crate::loader::read_document(resources, &absolute, self.budget()).map_err(|e| {
            if is_limit(&e) {
                return e;
            }
            let message = format!("cannot read the parameter document '{href}': {}", e.message());
            Error::new("SEPM0017", message).with_cause(e)
        })?;
        match crate::loader::document_element(&document) {
            Some(element) => format.apply_document(&element),
            None => Ok(()),
        }
    }

    /// The parameters of an `xsl:result-document`.
    fn format_for(self: &Rc<Self>, i: &Instruction, cx: &Cx, frame: &Frame) -> Result<Format> {
        let resolve = |prefix: &str| match prefix {
            "xml" => Some(nimloth_xdm::namespaces::XML.to_owned()),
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
                        token.split_once(':').filter(|(p, _)| nimloth_xdm::chars::is_ncname(p) && resolve(p).is_none());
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
                format.set(name, &value, &names).map_err(|e| match e.is("SEPM0016") || e.is("XTSE1570") {
                    // The value of an attribute value template (§5.6.1).
                    true => Error::new("XTDE0030", e.message()),
                    false => e,
                })?;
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
    pub(crate) fn write_in_parts(
        self: &Rc<Self>,
        out: &mut Out,
        builds_tree: bool,
        uri: Option<&str>,
        format: &Format,
    ) {
        let Some(destination) = &self.destination else { return };
        let place = || Place {
            rt: Rc::clone(self),
            destination: destination.clone(),
            uri: uri.map(str::to_owned),
            out: None,
            text: None,
        };
        let size = destination.size;
        let sink = || Box::new(Sink { place: place(), format: format.clone(), writer: None });
        if let Out::Tree(tree) = out {
            tree.write_to(sink(), size);
            return;
        }
        if let Target::Text(_) = destination.target {
            // Sequences need little memory.
            return;
        }
        // Errors are raised when the result is serialized as a whole.
        if format.check().is_err() {
            return;
        }
        let (items, place) = match (&format.params.item_separator, format.method) {
            (Some(separator), _) if builds_tree => {
                let mut tree = Tree::new(uri, true, &XSLT_RESULT);
                tree.write_to(sink(), size);
                (Items::Tree(Box::new(tree), separator.clone()), None)
            }
            (_, None) => (Items::Waiting(Vec::new(), Box::new(format.clone())), Some(place())),
            (_, Some(method)) => match ItemWriter::new(format.complete_with(method)) {
                Ok(writer) => (Items::Written(place(), Box::new(writer)), None),
                Err(_) => return,
            },
        };
        *out = Out::Parts(Box::new(ItemFlow { rt: Rc::clone(self), items, parts: 0, size, empty: true, place }));
    }

    /// `xsl:result-document` (§25.1)
    #[inline(never)]
    pub(crate) fn result_document(self: &Rc<Self>, i: &Instruction, cx: &Cx, frame: &mut Frame) -> Result<()> {
        if cx.dynamic.temporary {
            return Err(Error::new("XTDE1480", "xsl:result-document is evaluated while a temporary tree is written"));
        }
        self.bind_branch();
        let format = self.format_for(i, cx, frame)?;
        let href = self.optional_avt(&i.href, cx, frame)?.unwrap_or_default();
        // Characters that need to be escaped are (§5.8).
        let href = &*trim_xml_whitespace(&href).replace(' ', "%20");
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
            text: None,
        };
        self.results.borrow_mut().push(tree);
        self.result_uris.borrow_mut().insert(uri.clone());
        let output_uri = uri.as_deref().map(Rc::from);
        let cx = cx.with(|d| d.output_uri = output_uri);
        let mut own = format.out(builds_tree, uri.as_deref());
        // What was written cannot be undone by xsl:try, and validation needs all
        // of it.
        if self.attempts.get() == 0 && matches!(i.validate.how, Validation::Strip | Validation::Preserve) {
            self.write_in_parts(&mut own, builds_tree, uri.as_deref(), &format);
        }
        self.exec(&i.body, &cx, frame, &mut own)?;
        let (mut value, written) = format.finish(own, builds_tree, uri.as_deref(), self.budget())?;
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
        if self.result_uris.borrow().contains(&uri.map(str::to_owned)) {
            let name = uri.unwrap_or("the principal result");
            return Err(Error::new("XTDE1490", format!("there are two results with the URI '{name}'")));
        }
        self.check_unread(uri)
    }

    /// Whether a result that is about to be written has the file of a document that was read, under another
    /// name: with other capital letters, by a link.
    fn is_read_file(&self, uri: &str) -> bool {
        if self.destination.is_none() || !self.xpath.resources.allows_files() {
            return false;
        }
        let target = file_keys(uri);
        let mut files = self.read_files.borrow_mut();
        let (known, keys) = &mut *files;
        // Most results have new files.
        if target.is_empty() {
            return false;
        }
        for uri in self.read.borrow().iter() {
            if !known.contains(uri) {
                keys.extend(file_keys(uri));
                known.insert(uri.clone());
            }
        }
        #[cfg(windows)]
        let is_same = |key: &FileKey| match key {
            // A copy can have the same times.
            FileKey::Times(..) => self
                .read
                .borrow()
                .iter()
                .any(|other| file_keys(other).contains(key) && nimloth_functions::is_same_file(uri, other)),
            _ => true,
        };
        #[cfg(not(windows))]
        let is_same = |_: &FileKey| true;
        target.iter().any(|key| keys.contains(key) && is_same(key))
    }

    /// A document that was read, perhaps not up to its end, stays as it is.
    fn check_unread(&self, uri: Option<&str>) -> Result<()> {
        match uri.is_some_and(|uri| self.read.borrow().contains(uri) || self.is_read_file(uri)) {
            true => Err(Error::new("XTDE1500", "a document that was read cannot be written")),
            false => Ok(()),
        }
    }
}
