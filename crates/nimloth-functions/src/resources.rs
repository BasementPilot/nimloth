//! External resources available to `fn:doc`, `fn:unparsed-text`,
//! `fn:collection` and friends (F&O 3.1 §14.6, §14.8).
//!
//! Nimloth never touches the file system, the network or the process
//! environment unless the host opts in: documents, text resources and
//! collections are registered explicitly, `file:` URIs are read only when
//! [`Resources::allow_file_access`] is enabled, and environment variables
//! are visible only when the host supplies them.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use nimloth_xdm::budget::text_cost;
use nimloth_xdm::uri::{encode_path, file_uri_to_path};
use nimloth_xdm::{Document, Error, ErrorCategory, Item, NimlothCode, Result, Sequence, WorkBudget, XmlVersion};
use nimloth_xml::{ParseOptions, Reopen, ResourceResolver};

use crate::builtins::resources::must_pass;
use crate::context::FunctionContext;

/// The error of `fn:doc` for a document that could not be parsed. What is not supported and exceeded limits stay
/// what they are.
#[doc(hidden)]
pub fn unusable_document(uri: &str, error: Error) -> Error {
    if error.category() == ErrorCategory::Unsupported {
        return Error::unsupported(format!("cannot read '{uri}': {}", error.message())).with_cause(error);
    }
    if must_pass(&error) || error.is("FODC0002") {
        return error;
    }
    Error::new("FODC0002", format!("cannot parse '{uri}': {}", error.message())).with_cause(error)
}

/// Another spelling of a URI.
type Spelling = dyn Fn(&str) -> String + Send + Sync;

/// What tells a file from others, whatever name it has.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FileKey {
    Path(std::path::PathBuf),
    /// The device and the number of a file.
    Number(u64, u64),
    /// The length and when a file was made and changed: what there is on Windows without its own functions.
    Times(u64, std::time::SystemTime, std::time::SystemTime),
}

/// What identifies the file of a URI, or nothing if there is none.
#[doc(hidden)]
pub fn file_keys(uri: &str) -> Vec<FileKey> {
    let Some(path) = file_uri_to_path(uri) else { return Vec::new() };
    let Ok(data) = std::fs::metadata(&path) else { return Vec::new() };
    if !data.is_file() {
        return Vec::new();
    }
    // Other systems, such as WebAssembly, add nothing to the path.
    #[cfg_attr(not(any(unix, windows)), allow(unused_mut))]
    let mut keys: Vec<FileKey> = std::fs::canonicalize(&path).into_iter().map(FileKey::Path).collect();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        keys.push(FileKey::Number(data.dev(), data.ino()));
    }
    #[cfg(windows)]
    if let (Ok(made), Ok(changed), true) = (data.created(), data.modified(), data.len() > 0) {
        keys.push(FileKey::Times(data.len(), made, changed));
    }
    keys
}

/// Whether two files of the same length that were made and changed at the same time are the same one: then one cannot be
/// opened while nobody else may use the other. This is unknown, and taken for yes, if somebody uses one already.
#[cfg(windows)]
#[doc(hidden)]
pub fn is_same_file(a: &str, b: &str) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const IN_USE: Option<i32> = Some(32);
    let path = |uri: &str| file_uri_to_path(uri).unwrap_or_default();
    match std::fs::OpenOptions::new().read(true).share_mode(0).open(path(a)) {
        Ok(_held) => std::fs::File::open(path(b)).is_err_and(|error| error.raw_os_error() == IN_USE),
        Err(error) => error.raw_os_error() == IN_USE,
    }
}

/// The resources of a dynamic context.
#[derive(Clone, Default)]
pub struct Resources {
    documents: HashMap<String, Document>,
    texts: HashMap<String, Content>,
    collections: HashMap<Option<String>, Vec<Item>>,
    /// The URIs of documents in collections that the host has removed or replaced since.
    hidden: HashSet<(Option<String>, String)>,
    /// The documents in collections by their URIs.
    members: HashMap<String, nimloth_xdm::Node>,
    uri_collections: HashMap<Option<String>, Vec<String>>,
    readers: HashMap<String, Reader>,
    file_access: bool,
    /// The directory outside of which no file is read, if there is one.
    file_root: Option<Arc<Path>>,
    spelling: Option<Arc<Spelling>>,
    environment: Vec<(String, String)>,
    entity_resolver: Option<Arc<dyn ResourceResolver>>,
    skip_unknown_entities: bool,
    skip_element_whitespace: bool,
    xinclude: bool,
    without_xinclude_fixup: bool,
    default_language: Option<Box<str>>,
    transformer: Option<Arc<dyn Transformer>>,
    module_loader: Option<Arc<dyn ModuleLoader>>,
    /// The entities that documents lack, for all copies.
    skipped_entities: Arc<Mutex<BTreeSet<Box<str>>>>,
}

/// A text resource.
#[derive(Clone)]
enum Content {
    Bytes(Vec<u8>),
    /// A string of the host, which has no encoding any more.
    Text(Arc<str>),
}

impl Content {
    fn bytes(&self) -> Vec<u8> {
        match self {
            Content::Bytes(bytes) => bytes.clone(),
            Content::Text(text) => nimloth_xml::text_as_bytes(text),
        }
    }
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
    ///
    /// It takes the place of a text or [reader](Self::add_reader) with this URI. A
    /// [document](Self::add_document) stays what `fn:doc` returns.
    pub fn add_text(&mut self, uri: &str, bytes: Vec<u8>) {
        self.readers.remove(uri);
        self.texts.insert(uri.to_owned(), Content::Bytes(bytes));
    }

    /// The same for text that is already decoded: neither the encoding that an XML declaration in
    /// it names nor the one that `fn:unparsed-text` asks for matters.
    pub fn add_string(&mut self, uri: &str, text: &str) {
        self.readers.remove(uri);
        self.texts.insert(uri.to_owned(), Content::Text(Arc::from(text)));
    }

    /// A resource that is already decoded (see [`add_string`](Self::add_string)), without a byte order mark.
    pub fn string(&self, uri: &str) -> Option<&str> {
        match self.registered(&self.texts, uri)? {
            Content::Text(text) => Some(text.strip_prefix('\u{FEFF}').unwrap_or(text)),
            Content::Bytes(_) => None,
        }
    }

    /// Makes a document or text available under the absolute `uri` that is only
    /// read when it is needed, each time from the start. Stylesheets that can
    /// [stream](Self::reader) it do not need all of it in memory. It takes the place of
    /// everything else with this URI.
    pub fn add_reader(
        &mut self,
        uri: &str,
        open: impl Fn() -> std::io::Result<Box<dyn Read + Send>> + Send + Sync + 'static,
    ) {
        self.remove(uri);
        self.readers.insert(uri.to_owned(), Reader::Often(Arc::new(open)));
    }

    /// The same for something that can be read once only, such as standard input.
    /// Reading it a second time is an error. Where several parts of a stylesheet need the
    /// same content of it, that stays in memory.
    pub fn add_reader_once(&mut self, uri: &str, input: impl Read + Send + 'static) {
        self.remove(uri);
        self.readers.insert(uri.to_owned(), Reader::Once(Arc::new(Mutex::new(Some(Box::new(input))))));
    }

    /// Forgets the document, text or reader with this URI. Collections keep their documents.
    pub fn remove(&mut self, uri: &str) {
        self.documents.remove(uri);
        if self.members.remove(uri).is_some() {
            self.hidden.extend(self.collections.keys().map(|collection| (collection.clone(), uri.to_owned())));
        }
        self.texts.remove(uri);
        self.readers.remove(uri);
    }

    /// Defines a collection (`None` for the default collection).
    pub fn add_collection(&mut self, uri: Option<&str>, items: Vec<Item>) {
        let members = |items: &[Item]| -> Vec<(String, nimloth_xdm::Node)> {
            let nodes = items.iter().filter_map(Item::as_node);
            nodes.filter_map(|node| Some((node.document_uri()?.to_owned(), node.clone()))).collect()
        };
        let found = members(&items);
        let name = uri.map(str::to_owned);
        self.hidden.retain(|(collection, _)| *collection != name);
        if let Some(before) = self.collections.insert(name, items) {
            // Those of the one before are gone, except for documents that others have as well.
            let mut gone = HashSet::new();
            for (uri, node) in members(&before) {
                if self.members.get(&uri) == Some(&node) {
                    self.members.remove(&uri);
                    gone.insert(uri);
                }
            }
            let mut others: Vec<_> = self.collections.iter().collect();
            others.sort_by_key(|(collection, _)| *collection);
            for (collection, items) in others {
                for (uri, node) in members(items) {
                    if gone.contains(&uri) && !self.hidden.contains(&(collection.clone(), uri.clone())) {
                        self.members.entry(uri).or_insert(node);
                    }
                }
            }
        }
        for (uri, node) in found {
            self.members.entry(uri).or_insert(node);
        }
    }

    /// Defines a URI collection (`None` for the default one).
    pub fn add_uri_collection(&mut self, uri: Option<&str>, uris: Vec<String>) {
        self.uri_collections.insert(uri.map(str::to_owned), uris);
    }

    /// Allows `file:` URIs to be read from the file system.
    pub fn allow_file_access(&mut self, allow: bool) {
        self.file_access = allow;
        self.file_root = None;
    }

    /// Allows `file:` URIs to be read, but only files in `directory` and below it. Others are refused, also
    /// through `..` or a symbolic link, without telling whether they exist: for programs that may read what
    /// lies beside them and nothing else.
    ///
    /// The path is checked before the file is opened, so nobody untrusted should be able to change the
    /// directory.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0004` if it is not an accessible directory.
    pub fn allow_files_below(&mut self, directory: impl AsRef<Path>) -> Result<()> {
        let directory = directory.as_ref();
        let root = std::fs::canonicalize(directory).ok().filter(|root| root.is_dir()).ok_or_else(|| {
            let message = format!("'{}' is not an accessible directory", directory.display());
            Error::nimloth(NimlothCode::Resource, message)
        })?;
        self.file_root = Some(root.into());
        self.file_access = true;
        Ok(())
    }

    /// The path of a `file:` URI, or why it cannot be read. `None` for other URIs, and without file access.
    fn readable(&self, uri: &str) -> Option<std::result::Result<String, String>> {
        let path = if self.file_access { file_uri_to_path(uri)? } else { return None };
        let Some(root) = &self.file_root else { return Some(Ok(path)) };
        Some(match std::fs::canonicalize(&path) {
            Ok(real) if real.starts_with(root) => Ok(path),
            _ => Err(format!("cannot read {path}: the permitted directory has no such file")),
        })
    }

    /// Whether `file:` URIs can be read.
    #[doc(hidden)]
    pub fn allows_files(&self) -> bool {
        self.file_access
    }

    /// How documents and texts are looked up that are not registered under a URI as it is written.
    #[doc(hidden)]
    pub fn set_spelling(&mut self, spelling: impl Fn(&str) -> String + Send + Sync + 'static) {
        self.spelling = Some(Arc::new(spelling));
    }

    fn registered<'a, T>(&self, map: &'a HashMap<String, T>, uri: &str) -> Option<&'a T> {
        map.get(uri).or_else(|| map.get(&self.spelling.as_ref()?(uri)))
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

    /// The names of the entities that documents lack which were read with these resources, or with copies of
    /// them (see [`Resources::set_skip_unknown_entities`]), in alphabetical order.
    pub fn skipped_entities(&self) -> Vec<String> {
        let names = self.skipped_entities.lock().unwrap_or_else(PoisonError::into_inner);
        names.iter().map(|name| name.to_string()).collect()
    }

    /// Parses what one of these resources consists of.
    ///
    /// # Errors
    ///
    /// Those of [`nimloth_xml::parse_document_within`].
    #[doc(hidden)]
    pub fn parse(&self, bytes: &[u8], options: &ParseOptions, budget: &WorkBudget) -> Result<Document> {
        let document = nimloth_xml::parse_document_within(bytes, options, budget)?;
        self.note_skipped(&document);
        Ok(document)
    }

    /// Remembers which entities a document lacks.
    pub(crate) fn note_skipped(&self, document: &Document) {
        let mut skipped = document.skipped_entities().peekable();
        if skipped.peek().is_some() {
            let mut names = self.skipped_entities.lock().unwrap_or_else(PoisonError::into_inner);
            names.extend(skipped.map(Box::from));
        }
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

    /// Exposes the variables of the current process, except for those that are not Unicode.
    pub fn expose_process_environment(&mut self) {
        let text = |(name, value): (OsString, OsString)| Some((name.into_string().ok()?, value.into_string().ok()?));
        self.environment = std::env::vars_os().filter_map(text).collect();
    }

    /// A registered document, or a document of a collection whose
    /// document URI is `uri`.
    pub fn document(&self, uri: &str) -> Option<nimloth_xdm::Node> {
        if let Some(d) = self.registered(&self.documents, uri) {
            return Some(d.clone().detached().root());
        }
        self.members.get(uri).map(|node| node.clone().detached())
    }

    /// The raw bytes of a resource: registered text, or a file when file
    /// access is allowed. `None` when the resource is unknown.
    pub fn bytes(&self, uri: &str) -> Option<std::result::Result<Vec<u8>, String>> {
        if let Some(b) = self.registered(&self.texts, uri) {
            return Some(Ok(b.bytes()));
        }
        if let Some(open) = self.readers.get(uri) {
            let mut bytes = Vec::new();
            let read = open.open().and_then(|mut input| input.read_to_end(&mut bytes));
            return Some(read.map(|_| bytes).map_err(|e| format!("cannot read {uri}: {e}")));
        }
        let path = self.readable(uri)?;
        Some(path.and_then(|path| std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))))
    }

    /// The same for something whose text takes steps from `budget` afterwards: it is not read any further when there cannot
    /// be enough of them, or when the work was cancelled. So the input of a host need not have an end.
    ///
    /// # Errors
    ///
    /// Those of the budget.
    #[doc(hidden)]
    pub fn bytes_within(&self, uri: &str, budget: &WorkBudget) -> Result<Option<std::result::Result<Vec<u8>, String>>> {
        const PIECE: u64 = 1 << 16;
        let Some(reader) = self.readers.get(uri).filter(|_| self.registered(&self.texts, uri).is_none()) else {
            return Ok(self.bytes(uri));
        };
        let unread = |error: std::io::Error| Ok(Some(Err(format!("cannot read {uri}: {error}"))));
        let mut input = match reader.open() {
            Ok(input) => input,
            Err(error) => return unread(error),
        };
        let mut bytes = Vec::new();
        loop {
            match (&mut input).take(PIECE).read_to_end(&mut bytes) {
                Ok(0) => return Ok(Some(Ok(bytes))),
                Ok(_) => {}
                Err(error) => return unread(error),
            }
            let is_cancelled = budget.cancellation().is_some_and(|token| token.is_cancelled());
            if is_cancelled || text_cost(bytes.len()) > budget.remaining() {
                budget.spend(u64::MAX)?;
            }
        }
    }

    /// The same resources as for [`Self::bytes`], to be read piece by piece.
    /// `None` also for a registered document.
    pub fn reader(&self, uri: &str) -> Option<std::result::Result<ResourceReader, String>> {
        if self.document(uri).is_some() {
            return None;
        }
        if let Some(content) = self.registered(&self.texts, uri) {
            let bytes: Arc<[u8]> = Arc::from(content.bytes());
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
        let path = self.readable(uri)?;
        Some(path.and_then(|path| read_file(&path).map_err(|e| format!("cannot read {path}: {e}"))))
    }

    /// A collection: a registered one or, with file access, a directory
    /// (`file:` URI ending in `/`) whose files are parsed as XML.
    /// Parsing takes steps from `budget`.
    pub fn collection(&self, uri: Option<&str>, budget: &WorkBudget) -> Option<Result<Vec<Item>>> {
        if let Some(items) = self.collections.get(&uri.map(str::to_owned)) {
            return Some(Ok(items.iter().cloned().map(Item::detached).collect()));
        }
        let (dir, files) = self.directory(uri?)?;
        let mut items = Vec::with_capacity(files.len());
        for (name, file_uri) in files {
            let parsed = std::fs::read(format!("{dir}{name}"))
                .map_err(|e| Error::new("FODC0002", format!("cannot read {name}: {e}")))
                .and_then(|bytes| {
                    let options = self.source_options().document_uri(file_uri);
                    self.parse(&bytes, &options, budget).map_err(|e| match must_pass(&e) {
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

    /// The path of a directory and the files in it, by name with their URIs.
    fn directory(&self, uri: &str) -> Option<(String, Vec<(String, String)>)> {
        if !uri.ends_with('/') {
            return None;
        }
        let dir = self.readable(uri)?.ok()?;
        let entries = std::fs::read_dir(&dir).ok()?;
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        let with_uri = |name: String| {
            let mut file = uri.to_owned();
            encode_path(&mut file, &name);
            (name, file)
        };
        Some((dir, names.into_iter().map(with_uri).collect()))
    }

    /// A URI collection; collections of documents also serve as URI
    /// collections (their document URIs), and so do directories.
    pub fn uri_collection(&self, uri: Option<&str>) -> Option<Vec<String>> {
        if let Some(u) = self.uri_collections.get(&uri.map(str::to_owned)) {
            return Some(u.clone());
        }
        let Some(items) = self.collections.get(&uri.map(str::to_owned)) else {
            return Some(self.directory(uri?)?.1.into_iter().map(|(_, uri)| uri).collect());
        };
        Some(
            items
                .iter()
                .filter_map(|i| match i {
                    Item::Node(n) => n.document_uri().map(str::to_owned),
                    _ => None,
                })
                .collect(),
        )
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
    check_characters(&text, version)?;
    Ok(text)
}

/// `FOUT1190` for characters that XML does not have.
pub(crate) fn check_characters(text: &str, version: XmlVersion) -> Result<()> {
    match text.chars().find(|c| !version.allows(*c)) {
        Some(c) => {
            let message = format!("the resource contains the non-XML character U+{:04X}", u32::from(c));
            Err(Error::new("FOUT1190", message))
        }
        None => Ok(()),
    }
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
    #[cfg_attr(target_family = "wasm", ignore = "needs a temporary directory")]
    fn files_below_one_directory() {
        let outer = std::env::temp_dir().join(format!("nimloth-below-{}", std::process::id()));
        let inner = outer.join("inner");
        std::fs::create_dir_all(inner.join("deeper")).unwrap();
        for file in ["outside.txt", "inner/a.txt", "inner/deeper/b.txt"] {
            std::fs::write(outer.join(file), file).unwrap();
        }
        let uri = |name: &str| format!("{}/{name}", nimloth_xdm::uri::file_path_to_uri(&outer.display().to_string()));
        let mut resources = Resources::new();
        resources.allow_files_below(&inner).unwrap();
        let read =
            |name: &str| (resources.bytes(&uri(name)).unwrap(), resources.reader(&uri(name)).unwrap().map(|_| ()));
        for inside in ["inner/a.txt", "inner/deeper/b.txt", "inner/deeper/../a.txt"] {
            let (bytes, reader) = read(inside);
            assert!(bytes.is_ok() && reader.is_ok(), "{inside}");
        }
        for outside in ["outside.txt", "inner/../outside.txt", "inner/%2e%2e/outside.txt", "none.txt", "inner/none.txt"]
        {
            let (bytes, reader) = read(outside);
            assert!(bytes.unwrap_err().contains("permitted"), "{outside}");
            assert!(reader.unwrap_err().contains("permitted"), "{outside}");
        }
        assert_eq!(resources.uri_collection(Some(&uri("inner/"))).unwrap().len(), 1);
        assert!(resources.uri_collection(Some(&uri(""))).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outer.join("outside.txt"), inner.join("link.txt")).unwrap();
            assert!(read("inner/link.txt").0.is_err());
        }
        assert!(resources.allow_files_below(inner.join("a.txt")).is_err());
        std::fs::remove_dir_all(&outer).unwrap();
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
