//! External resources available to `fn:doc`, `fn:unparsed-text`,
//! `fn:collection` and friends (F&O 3.1 §14.6, §14.8).
//!
//! Nimloth never touches the file system, the network or the process
//! environment unless the host opts in: documents, text resources and
//! collections are registered explicitly, `file:` URIs are read only when
//! [`Resources::allow_file_access`] is enabled, and environment variables
//! are visible only when the host supplies them.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};

use nimloth_xdm::uri::file_uri_to_path;
use nimloth_xdm::{Document, Error, Item, Result, Sequence, WorkBudget, XmlVersion};
use nimloth_xml::{ParseOptions, Reopen, ResourceResolver};

use crate::builtins::resources::must_pass;
use crate::context::FunctionContext;

/// The resources of a dynamic context.
#[derive(Clone, Default)]
pub struct Resources {
    documents: HashMap<String, Document>,
    texts: HashMap<String, Vec<u8>>,
    collections: HashMap<Option<String>, Vec<Item>>,
    uri_collections: HashMap<Option<String>, Vec<String>>,
    readers: HashMap<String, Reader>,
    file_access: bool,
    environment: Vec<(String, String)>,
    entity_resolver: Option<Arc<dyn ResourceResolver>>,
    skip_unknown_entities: bool,
    skip_element_whitespace: bool,
    xinclude: bool,
    without_xinclude_fixup: bool,
    default_language: Option<Box<str>>,
    transformer: Option<Arc<dyn Transformer>>,
    module_loader: Option<Arc<dyn ModuleLoader>>,
}

type Input = Box<dyn Read + Send>;

/// Something that is only read when it is needed.
#[derive(Clone)]
enum Reader {
    /// Each time from the start.
    Often(Arc<dyn Fn() -> std::io::Result<Input> + Send + Sync>),
    Once(Arc<Mutex<Option<Input>>>),
}

impl Reader {
    fn open(&self) -> std::io::Result<Input> {
        match self {
            Reader::Often(open) => open(),
            Reader::Once(input) => {
                let input = input.lock().unwrap_or_else(PoisonError::into_inner).take();
                input.ok_or_else(|| std::io::Error::other("it can only be read once"))
            }
        }
    }
}

/// A resource to be read piece by piece.
pub struct ResourceReader {
    /// All of it, from the start.
    pub input: Box<dyn Read + Send>,
    /// Reads it again from any place, if that is possible.
    pub again: Option<Arc<Reopen>>,
}

impl std::fmt::Debug for ResourceReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResourceReader").field("again", &self.again.is_some()).finish_non_exhaustive()
    }
}

/// An XQuery processor for `fn:load-xquery-module`.
pub trait ModuleLoader: Send + Sync {
    /// Loads the library module with the namespace `uri`. `options` is a
    /// map. The result is the map of its variables and functions.
    ///
    /// # Errors
    ///
    /// `FOQM0001` to `FOQM0006`, and the dynamic errors of the module.
    fn load(&self, context: &mut dyn FunctionContext, uri: &str, options: &Sequence) -> Result<Sequence>;
}

/// An XSLT processor for `fn:transform`.
pub trait Transformer: Send + Sync {
    /// Runs the transformation that `options`, a map, describes. The result
    /// is the map of its results.
    ///
    /// # Errors
    ///
    /// `FOXT0001` to `FOXT0006`, and the errors of the stylesheet.
    fn transform(&self, context: &mut dyn FunctionContext, options: &Sequence) -> Result<Sequence>;
}

fn started(again: Arc<Reopen>, uri: &str) -> std::result::Result<ResourceReader, String> {
    let input = again(0).map_err(|e| format!("cannot read {uri}: {e}"))?;
    Ok(ResourceReader { input, again: Some(again) })
}

/// Reads a file that does not change in the meantime.
fn read_file(path: &str) -> std::io::Result<ResourceReader> {
    let input = std::fs::File::open(path)?;
    let state = |file: &std::fs::File| file.metadata().map(|m| (m.is_file(), m.len(), m.modified().ok()));
    let before = state(&input)?;
    // Pipes and devices cannot be read again.
    if !before.0 {
        return Ok(ResourceReader { input: Box::new(input), again: None });
    }
    let path = path.to_owned();
    let again = move |from| {
        let mut input = std::fs::File::open(&path)?;
        if state(&input)? != before {
            return Err(std::io::Error::other("the file was changed"));
        }
        std::io::Seek::seek(&mut input, std::io::SeekFrom::Start(from))?;
        Ok(Box::new(input) as Input)
    };
    Ok(ResourceReader { input: Box::new(input), again: Some(Arc::new(again)) })
}

impl std::fmt::Debug for Resources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resources")
            .field("documents", &self.documents.keys().collect::<Vec<_>>())
            .field("texts", &self.texts.keys().collect::<Vec<_>>())
            .field("file_access", &self.file_access)
            .finish()
    }
}

impl Resources {
    /// No resources.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the processor behind `fn:transform`. Without one the function
    /// raises `FOXT0004`.
    pub fn set_transformer(&mut self, transformer: Option<Arc<dyn Transformer>>) {
        self.transformer = transformer;
    }

    /// The processor behind `fn:transform`.
    pub fn transformer(&self) -> Option<Arc<dyn Transformer>> {
        self.transformer.clone()
    }

    /// Sets the processor behind `fn:load-xquery-module`. Without one the
    /// function raises `FOQM0006`.
    pub fn set_module_loader(&mut self, loader: Option<Arc<dyn ModuleLoader>>) {
        self.module_loader = loader;
    }

    /// The processor behind `fn:load-xquery-module`.
    pub fn module_loader(&self) -> Option<Arc<dyn ModuleLoader>> {
        self.module_loader.clone()
    }

    /// Sets the language of `fn:default-language`, `en` by default: a tag such
    /// as `fr-CA`. It is also that of number words, months and so on where the
    /// expression does not name one; English takes the place of languages that
    /// these functions do not know.
    ///
    /// # Errors
    ///
    /// `FORG0001` if this is no `xs:language`.
    pub fn set_default_language(&mut self, tag: &str) -> Result<()> {
        let tag = nimloth_xdm::atomic::cast_from_str(tag, nimloth_xdm::AtomicType::Language)?;
        self.default_language = Some(Box::from(tag.string_value()));
        Ok(())
    }

    /// The default language.
    pub fn default_language(&self) -> &str {
        self.default_language.as_deref().unwrap_or("en")
    }

    /// Makes `document` available to `fn:doc` under the absolute `uri`.
    pub fn add_document(&mut self, uri: &str, document: Document) {
        self.documents.insert(uri.to_owned(), document);
    }

    /// Makes a text resource (raw bytes) available to `fn:unparsed-text`
    /// and `fn:json-doc` under the absolute `uri`; it is also parsed on
    /// demand by `fn:doc`.
    pub fn add_text(&mut self, uri: &str, bytes: Vec<u8>) {
        self.texts.insert(uri.to_owned(), bytes);
    }

    /// Makes a document or text available under the absolute `uri` that is only
    /// read when it is needed, each time from the start. Stylesheets that can
    /// [stream](Self::reader) it do not need all of it in memory.
    pub fn add_reader(
        &mut self,
        uri: &str,
        open: impl Fn() -> std::io::Result<Box<dyn Read + Send>> + Send + Sync + 'static,
    ) {
        self.readers.insert(uri.to_owned(), Reader::Often(Arc::new(open)));
    }

    /// The same for something that can be read once only, such as standard input.
    /// Reading it a second time is an error. Where several parts of a stylesheet need the
    /// same content of it, that stays in memory.
    pub fn add_reader_once(&mut self, uri: &str, input: impl Read + Send + 'static) {
        self.readers.insert(uri.to_owned(), Reader::Once(Arc::new(Mutex::new(Some(Box::new(input))))));
    }

    /// Defines a collection (`None` for the default collection).
    pub fn add_collection(&mut self, uri: Option<&str>, items: Vec<Item>) {
        self.collections.insert(uri.map(str::to_owned), items);
    }

    /// Defines a URI collection (`None` for the default one).
    pub fn add_uri_collection(&mut self, uri: Option<&str>, uris: Vec<String>) {
        self.uri_collections.insert(uri.map(str::to_owned), uris);
    }

    /// Allows `file:` URIs to be read from the file system.
    pub fn allow_file_access(&mut self, allow: bool) {
        self.file_access = allow;
    }

    /// Lets documents that `fn:doc`, `fn:collection` and `fn:parse-xml`
    /// parse refer to external entities and DTDs, which `resolver` loads.
    /// Without it they are never loaded, even with file access.
    pub fn set_entity_resolver(&mut self, resolver: Option<Arc<dyn ResourceResolver>>) {
        self.entity_resolver = resolver;
    }

    /// Whether these documents lack what entities stand for that are not
    /// known, instead of being an error (see
    /// [`ParseOptions::skip_unknown_entities`]).
    pub fn set_skip_unknown_entities(&mut self, skip: bool) {
        self.skip_unknown_entities = skip;
    }

    /// The options for parsing a document.
    pub fn parse_options(&self) -> ParseOptions {
        ParseOptions::default().resolver(self.entity_resolver.clone()).skip_unknown_entities(self.skip_unknown_entities)
    }

    /// Whether `xi:include` elements in the documents that `fn:doc`,
    /// `fn:document` and `fn:collection` read are replaced by what they refer to
    /// (see [`ParseOptions::xinclude`]). That comes from the resolver for
    /// entities. Stylesheets, schemas, modules and what `fn:parse-xml` parses
    /// stay as they are.
    pub fn set_xinclude(&mut self, include: bool) {
        self.xinclude = include;
    }

    /// Whether these documents lack the white space in elements that can only
    /// contain elements by their DTD (see
    /// [`ParseOptions::skip_element_whitespace`]).
    pub fn set_skip_element_whitespace(&mut self, skip: bool) {
        self.skip_element_whitespace = skip;
    }

    /// Whether elements that were included get `xml:base` and `xml:lang` (see
    /// [`ParseOptions::xinclude_fixup`]), as they do by default.
    pub fn set_xinclude_fixup(&mut self, fixup: bool) {
        self.without_xinclude_fixup = !fixup;
    }

    /// The options for the documents that expressions ask for.
    pub fn source_options(&self) -> ParseOptions {
        self.parse_options()
            .xinclude(self.xinclude)
            .xinclude_fixup(!self.without_xinclude_fixup)
            .skip_element_whitespace(self.skip_element_whitespace)
    }

    /// Sets the environment variables visible to
    /// `fn:environment-variable` (none by default).
    pub fn set_environment_variables(&mut self, variables: Vec<(String, String)>) {
        self.environment = variables;
    }

    /// Exposes the variables of the current process.
    pub fn expose_process_environment(&mut self) {
        self.environment = std::env::vars().collect();
    }

    /// A registered document, or a document of a collection whose
    /// document URI is `uri`.
    pub fn document(&self, uri: &str) -> Option<nimloth_xdm::Node> {
        if let Some(d) = self.documents.get(uri) {
            return Some(d.root());
        }
        self.collections.values().flatten().find_map(|i| match i {
            Item::Node(n) if n.document_uri() == Some(uri) => Some(n.clone()),
            _ => None,
        })
    }

    /// The raw bytes of a resource: registered text, or a file when file
    /// access is allowed. `None` when the resource is unknown.
    pub fn bytes(&self, uri: &str) -> Option<std::result::Result<Vec<u8>, String>> {
        if let Some(b) = self.texts.get(uri) {
            return Some(Ok(b.clone()));
        }
        if let Some(open) = self.readers.get(uri) {
            let mut bytes = Vec::new();
            let read = open.open().and_then(|mut input| input.read_to_end(&mut bytes));
            return Some(read.map(|_| bytes).map_err(|e| format!("cannot read {uri}: {e}")));
        }
        if self.file_access {
            if let Some(path) = file_uri_to_path(uri) {
                return Some(std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}")));
            }
        }
        None
    }

    /// The same resources as for [`Self::bytes`], to be read piece by piece.
    /// `None` also for a registered document.
    pub fn reader(&self, uri: &str) -> Option<std::result::Result<ResourceReader, String>> {
        if self.document(uri).is_some() {
            return None;
        }
        if let Some(bytes) = self.texts.get(uri) {
            let bytes: Arc<[u8]> = Arc::from(bytes.as_slice());
            let again = move |from| {
                let mut input = std::io::Cursor::new(Arc::clone(&bytes));
                input.set_position(from);
                Ok(Box::new(input) as Input)
            };
            return Some(started(Arc::new(again), uri));
        }
        if let Some(open) = self.readers.get(uri) {
            return Some(match open {
                Reader::Once(_) => {
                    let input = open.open().map_err(|e| format!("cannot read {uri}: {e}"));
                    input.map(|input| ResourceReader { input, again: None })
                }
                Reader::Often(open) => {
                    let open = Arc::clone(open);
                    let again = move |from| {
                        let mut input = open()?;
                        std::io::copy(&mut (&mut input).take(from), &mut std::io::sink())?;
                        Ok(input)
                    };
                    started(Arc::new(again), uri)
                }
            });
        }
        let path = if self.file_access { file_uri_to_path(uri)? } else { return None };
        Some(read_file(&path).map_err(|e| format!("cannot read {path}: {e}")))
    }

    /// A collection: a registered one or, with file access, a directory
    /// (`file:` URI ending in `/`) whose files are parsed as XML.
    /// Parsing takes steps from `budget`.
    pub fn collection(&self, uri: Option<&str>, budget: &WorkBudget) -> Option<Result<Vec<Item>>> {
        if let Some(items) = self.collections.get(&uri.map(str::to_owned)) {
            return Some(Ok(items.clone()));
        }
        let uri = uri.filter(|u| self.file_access && u.ends_with('/'))?;
        let dir = file_uri_to_path(uri)?;
        let entries = std::fs::read_dir(&dir).ok()?;
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        let mut items = Vec::with_capacity(names.len());
        for name in names {
            let file_uri = format!("{uri}{name}");
            let parsed = std::fs::read(format!("{dir}{name}"))
                .map_err(|e| Error::new("FODC0002", format!("cannot read {name}: {e}")))
                .and_then(|bytes| {
                    let options = self.source_options().document_uri(file_uri);
                    nimloth_xml::parse_document_within(&bytes, &options, budget).map_err(|e| match must_pass(&e) {
                        true => e,
                        false => Error::new("FODC0002", format!("cannot parse {name}: {}", e.message())),
                    })
                });
            match parsed {
                Ok(d) => items.push(Item::Node(d.root())),
                Err(e) => return Some(Err(e)),
            }
        }
        Some(Ok(items))
    }

    /// A URI collection; collections of documents also serve as URI
    /// collections (their document URIs).
    pub fn uri_collection(&self, uri: Option<&str>) -> Option<Vec<String>> {
        if let Some(u) = self.uri_collections.get(&uri.map(str::to_owned)) {
            return Some(u.clone());
        }
        self.collections.get(&uri.map(str::to_owned)).map(|items| {
            items
                .iter()
                .filter_map(|i| match i {
                    Item::Node(n) => n.document_uri().map(str::to_owned),
                    _ => None,
                })
                .collect()
        })
    }

    /// The visible environment variables.
    pub fn environment(&self) -> &[(String, String)] {
        &self.environment
    }
}

/// Decodes a text resource (F&O 3.1 §14.6.5): `encoding` is used if given;
/// otherwise a byte order mark, then UTF-8. Supported encodings are UTF-8,
/// UTF-16, UTF-32 and those of [`decode_legacy`](nimloth_xml::decode_legacy). Undecodable octets raise
/// `FOUT1190`, or `FOUT1200` when the encoding had to be assumed;
/// characters that `version` of XML does not permit raise `FOUT1190`.
///
/// # Errors
///
/// `FOUT1190` and `FOUT1200`.
pub fn decode_text(bytes: &[u8], encoding: Option<&str>, version: XmlVersion) -> Result<String> {
    let text = decode_any(bytes, encoding)?;
    if let Some(c) = text.chars().find(|c| !version.allows(*c)) {
        return Err(Error::new(
            "FOUT1190",
            format!("the resource contains the non-XML character U+{:04X}", u32::from(c)),
        ));
    }
    Ok(text)
}

/// The same with all characters, as JSON can have more of them than XML.
pub(crate) fn decode_any(bytes: &[u8], encoding: Option<&str>) -> Result<String> {
    let code = if encoding.is_some() { "FOUT1190" } else { "FOUT1200" };
    let decoded = nimloth_xml::decode_text(bytes, encoding);
    decoded.map(|(text, _)| text).map_err(|e| Error::new(code, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bytes: &[u8], encoding: Option<&str>) -> Result<String> {
        decode_text(bytes, encoding, XmlVersion::V1_0)
    }

    fn rest(reader: &ResourceReader, from: u64) -> std::io::Result<String> {
        let mut out = String::new();
        let again = reader.again.as_ref().ok_or_else(|| std::io::Error::other("only once"))?;
        again(from)?.read_to_string(&mut out)?;
        Ok(out)
    }

    #[test]
    fn reading_again() {
        let mut resources = Resources::new();
        resources.add_text("urn:text", b"abcdef".to_vec());
        resources.add_reader("urn:reader", || Ok(Box::new(&b"abcdef"[..])));
        resources.add_reader_once("urn:once", &b"abcdef"[..]);
        for uri in ["urn:text", "urn:reader"] {
            let mut reader = resources.reader(uri).unwrap().unwrap_or_else(|e| panic!("{e}"));
            let mut all = String::new();
            reader.input.read_to_string(&mut all).unwrap();
            let parts = [0, 4, 6, 9, 2].map(|from| rest(&reader, from).unwrap());
            assert_eq!((all.as_str(), parts), ("abcdef", ["abcdef", "ef", "", "", "cdef"].map(str::to_owned)));
        }
        let mut reader = resources.reader("urn:once").unwrap().unwrap_or_else(|e| panic!("{e}"));
        assert!(reader.again.is_none());
        let mut all = String::new();
        reader.input.read_to_string(&mut all).unwrap();
        assert_eq!(all, "abcdef");
        assert!(resources.reader("urn:once").unwrap().err().unwrap().contains("once"));
        assert!(resources.bytes("urn:once").unwrap().is_err());
        assert!(resources.reader("urn:none").is_none());
    }

    #[test]
    #[cfg_attr(target_family = "wasm", ignore = "needs a temporary directory")]
    fn files_that_change() {
        let path = std::env::temp_dir().join(format!("nimloth-again-{}.txt", std::process::id()));
        let name = path.display().to_string();
        std::fs::write(&path, "abcdef").unwrap();
        let reader = read_file(&name).unwrap();
        assert_eq!(rest(&reader, 3).unwrap(), "def");
        std::fs::write(&path, "abcdefg").unwrap();
        let error = rest(&reader, 3).unwrap_err();
        drop(reader);
        std::fs::remove_file(&path).unwrap();
        assert!(error.to_string().contains("changed"), "{error}");
        assert!(read_file(&name).is_err());
    }

    #[test]
    fn decoding() {
        assert_eq!(text(b"\xEF\xBB\xBFabc", None).unwrap(), "abc");
        assert_eq!(text(b"\xFF\xFEa\x00", None).unwrap(), "a");
        assert_eq!(text(b"\xE9", Some("iso-8859-1")).unwrap(), "\u{e9}");
        assert!(text(b"\xE9", None).unwrap_err().is("FOUT1200"));
        assert_eq!(text(b"\x80", Some("windows-1252")).unwrap(), "\u{20AC}");
        assert!(text(b"\x81", Some("windows-1252")).unwrap_err().is("FOUT1190"));
        assert_eq!(text(b"\xFF\xFE\0\0a\0\0\0", Some("utf-32")).unwrap(), "a");
        assert_eq!(text(b"\0\0\0a", Some("utf-32")).unwrap(), "a");
        assert_eq!(text(b"\x93\xFA", Some("shift_jis")).unwrap(), "\u{65E5}");
        assert!(text(b"\x93", Some("shift_jis")).unwrap_err().is("FOUT1190"));
        // An explicit encoding wins over a byte order mark.
        assert!(text(b"\xFF\xFEa\x00", Some("utf-8")).unwrap_err().is("FOUT1190"));
        assert_eq!(text(b"\xFF\xFEa\x00", Some("utf-16")).unwrap(), "a");
        assert!(text(b"a", Some("EBCDIC")).unwrap_err().is("FOUT1190"));
        assert!(text(b"\x01", None).unwrap_err().is("FOUT1190"));
    }
}
