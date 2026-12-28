//! The documents that are open or near to those that are, and how they refer to each other.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use nimloth::uri;

use super::check::Line;
use super::query::{module_locations, schema_locations};
use super::scan::{Scan, split, unescape};
use super::text::Text;

pub(crate) const XSL: &str = "http://www.w3.org/1999/XSL/Transform";
pub(crate) const XSD: &str = "http://www.w3.org/2001/XMLSchema";
pub(crate) const SCH: &str = "http://purl.oclc.org/dsdl/schematron";
const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// How many files of a folder are looked at, how deep, and how large they can be.
const MAX_FILES: usize = 5_000;
const MAX_DEPTH: usize = 12;
const MAX_BYTES: u64 = 4 << 20;

/// What a document is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Language {
    Xslt,
    Schematron,
    Xsd,
    XQuery,
    /// Any other XML.
    Xml,
    /// A DTD or an entity: something that XML documents refer to, but no document.
    Entity,
}

/// What tells whether a file has changed.
type Version = Option<(SystemTime, u64)>;

/// A document, as it is in the editor or in its file.
pub(crate) struct Source {
    pub uri: String,
    pub language: Language,
    pub text: Text,
    /// Empty for XQuery.
    pub scan: Scan,
    /// The documents that this one is made of besides itself.
    pub parts: Vec<String>,
    /// The schemas that it imports without being made of them.
    pub uses: Vec<String>,
    /// Whether the text is in an editor.
    pub is_open: bool,
    version: Version,
    /// The document, or why there is none, once somebody has asked.
    pub parsed: RefCell<Option<nimloth::Result<nimloth::Document>>>,
    /// What is in the lines that somebody has asked for.
    pub lines: RefCell<HashMap<u32, Rc<Line>>>,
    pub entities: Entities,
}

/// The texts of DTDs and entities that are open, by their URIs. Parsers can ask for them.
#[derive(Clone, Default)]
pub(crate) struct Entities(Arc<Mutex<HashMap<String, String>>>);

impl Entities {
    fn set(&self, uri: &str, text: Option<String>) {
        let mut texts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match text {
            Some(text) => _ = texts.insert(uri.to_owned(), text),
            None => _ = texts.remove(uri),
        }
    }

    /// The text as UTF-8, whatever encoding the file has.
    pub fn bytes(&self, uri: &str) -> Option<Vec<u8>> {
        let texts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let text = texts.get(&normalized(uri))?;
        let declaration = text.strip_prefix("<?xml").and_then(|rest| rest.split_once("?>")).map_or("", |(d, _)| d);
        let encoding = declaration.split_once("encoding").and_then(|(_, rest)| {
            let value = rest.trim_start().strip_prefix('=')?.trim_start();
            let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            value.get(1..)?.split(quote).next()
        });
        Some(match encoding.filter(|name| !name.is_empty()) {
            Some(name) => text.replacen(name, "UTF-8", 1).into_bytes(),
            None => text.clone().into_bytes(),
        })
    }
}

#[derive(Default)]
pub(crate) struct Project {
    /// By their normalized URIs.
    sources: HashMap<String, Rc<Source>>,
    /// How the editor calls the open documents.
    names: BTreeMap<String, String>,
    folders: Vec<PathBuf>,
    seen: HashSet<PathBuf>,
    entities: Entities,
}

/// The same URI for the same file, however an editor escapes it.
pub(crate) fn normalized(uri: &str) -> String {
    let Some(rest) = uri::after_file_scheme(uri).and_then(|rest| rest.strip_prefix("///")) else {
        return uri.to_owned();
    };
    let mut rest = rest.to_owned();
    // `d%3A/` and `d:/` are drives of Windows.
    if rest.get(1..4).is_some_and(|c| c.eq_ignore_ascii_case("%3A")) {
        rest.replace_range(1..4, ":");
    }
    if rest.as_bytes().get(1) == Some(&b':') {
        if let Some(drive) = rest.get_mut(..1) {
            drive.make_ascii_uppercase();
        }
    }
    match uri::file_uri_to_path(&format!("file:///{rest}")) {
        Some(path) => uri::file_path_to_uri(&as_on_disk(path)),
        None => uri.to_owned(),
    }
}

/// The path of a file with the capital letters that it has, where they make no difference.
fn as_on_disk(path: String) -> String {
    if !cfg!(any(windows, target_os = "macos")) {
        return path;
    }
    let Ok(real) = std::fs::canonicalize(&path) else { return path };
    with_letters_of(&path.replace('\\', "/"), &real.display().to_string().replace('\\', "/"))
}

/// The path with the capital letters of the real one, from the end up to the first name that is another one: links and
/// short names such as `RUNNER~1` lead to other names.
fn with_letters_of(path: &str, real: &str) -> String {
    let mut names: Vec<&str> = path.split('/').collect();
    for (name, real) in names.iter_mut().rev().zip(real.rsplit('/')) {
        if name.to_lowercase() != real.to_lowercase() {
            break;
        }
        *name = real;
    }
    names.join("/")
}

/// The normalized URI that a reference in a document means, without its fragment.
pub(crate) fn resolved(base: &str, href: &str) -> Option<String> {
    let href = href.split('#').next().filter(|href| !href.is_empty())?;
    let uri = if uri::is_absolute(href) { Some(href.to_owned()) } else { uri::resolve(base, href) };
    uri.map(|uri| normalized(&uri))
}

fn extension(uri: &str) -> String {
    uri.rsplit(['.', '/']).next().unwrap_or_default().to_ascii_lowercase()
}

/// Whether something is a DTD or an entity.
pub(crate) fn is_entity(uri: &str) -> bool {
    matches!(extension(uri).as_str(), "dtd" | "ent" | "mod")
}

fn language_of(uri: &str, text: &str, scan: &Scan) -> Language {
    let extension = extension(uri);
    if is_entity(uri) {
        return Language::Entity;
    }
    if matches!(extension.as_str(), "xq" | "xqy" | "xql" | "xqm" | "xquery") {
        return Language::XQuery;
    }
    let Some(root) = scan.root() else {
        return match extension.as_str() {
            "xsl" | "xslt" => Language::Xslt,
            _ if text.trim_start().starts_with("xquery ") => Language::XQuery,
            _ => Language::Xml,
        };
    };
    let (namespace, name) = scan.expanded(root);
    match namespace.as_str() {
        XSL => Language::Xslt,
        XSD if name == "schema" => Language::Xsd,
        SCH => Language::Schematron,
        _ if matches!(extension.as_str(), "xsl" | "xslt") => Language::Xslt,
        _ => Language::Xml,
    }
}

/// The documents of which one is made, as it refers to them.
fn references(language: Language, text: &str, scan: &Scan) -> Vec<String> {
    let wanted: &[(&str, &str)] = match language {
        Language::Xslt => &[("include", "href"), ("import", "href")],
        Language::Schematron => &[("include", "href"), ("extends", "href")],
        Language::Xsd => &[
            ("include", "schemaLocation"),
            ("redefine", "schemaLocation"),
            ("override", "schemaLocation"),
            ("import", "schemaLocation"),
        ],
        Language::XQuery => return module_locations(text),
        Language::Xml | Language::Entity => return Vec::new(),
    };
    let mut found = Vec::new();
    for element in 0..scan.elements.len() {
        let (_, local) = split(scan.name(element));
        if let Some((_, attribute)) = wanted.iter().find(|(name, _)| *name == local) {
            if matches!(scan.expanded(element).0.as_str(), XSL | XSD | SCH) {
                found.extend(scan.value(element, attribute));
            }
        }
    }
    found
}

/// The locations of the schemas that a program imports.
fn imports(language: Language, text: &str, scan: &Scan) -> Vec<String> {
    match language {
        Language::XQuery => schema_locations(text),
        Language::Xslt => {
            let elements = (0..scan.elements.len()).filter(|i| split(scan.name(*i)).1 == "import-schema");
            elements.filter_map(|i| scan.value(i, "schema-location")).collect()
        }
        _ => Vec::new(),
    }
}

/// What an XML document says about its schemas. `true` stands for rules in Schematron.
pub(crate) fn schemas_of(scan: &Scan) -> Vec<(bool, String)> {
    let mut found = Vec::new();
    for instruction in scan.instructions("xml-model") {
        // It looks like the attributes of an element.
        let tag = Scan::new(&format!("<x {instruction}>"));
        let Some(href) = tag.value(0, "href") else { continue };
        let kind = tag.value(0, "schematypens").unwrap_or_default();
        if kind == SCH || href.ends_with(".sch") {
            found.push((true, href));
        } else if kind == XSD || href.ends_with(".xsd") {
            found.push((false, href));
        }
    }
    for attribute in scan.elements.first().into_iter().flat_map(|e| &e.attributes) {
        let (prefix, local) = split(scan.slice(&attribute.name));
        if prefix.is_empty() || scan.namespace(Some(0), prefix).as_deref() != Some(XSI) {
            continue;
        }
        let value = unescape(scan.slice(&attribute.value)).0;
        match local {
            "noNamespaceSchemaLocation" => found.push((false, value.trim().to_owned())),
            "schemaLocation" => {
                found.extend(value.split_ascii_whitespace().skip(1).step_by(2).map(|l| (false, l.to_owned())));
            }
            _ => {}
        }
    }
    found
}

impl Source {
    /// A part of the text, with spaces in the place of comments and other markup that is no element.
    pub fn without_markup(&self, range: &Range<usize>) -> String {
        let mut bytes = self.text.as_str().get(range.clone()).unwrap_or_default().as_bytes().to_vec();
        for other in self.scan.others.iter().filter(|other| other.start < range.end && range.start < other.end) {
            let inner = other.start.saturating_sub(range.start)..other.end.min(range.end) - range.start;
            bytes.get_mut(inner).into_iter().for_each(|part| part.fill(b' '));
        }
        // What is replaced begins and ends between characters.
        String::from_utf8(bytes).unwrap_or_default()
    }

    fn new(uri: &str, text: String, is_open: bool, version: Version, entities: &Entities) -> Source {
        let mut scan = Scan::new(&text);
        let language = language_of(uri, &text, &scan);
        if matches!(language, Language::XQuery | Language::Entity) {
            scan = Scan::default();
        }
        let parts = references(language, &text, &scan).into_iter().filter_map(|href| resolved(uri, &href));
        let parts = parts.filter(|part| part != uri).collect();
        let uses = imports(language, &text, &scan).into_iter().filter_map(|href| resolved(uri, &href)).collect();
        Source {
            uri: uri.to_owned(),
            language,
            text: Text::new(text),
            scan,
            parts,
            uses,
            is_open,
            version,
            parsed: RefCell::default(),
            lines: RefCell::default(),
            entities: entities.clone(),
        }
    }
}

impl Project {
    pub fn add_folder(&mut self, uri: &str) {
        if let Some(path) = uri::file_uri_to_path(&normalized(uri)) {
            self.folders.push(PathBuf::from(path));
        }
    }

    /// Takes the text of an editor.
    pub fn open(&mut self, name: &str, text: String) {
        let uri = normalized(name);
        if is_entity(&uri) {
            self.entities.set(&uri, Some(text.clone()));
        }
        self.sources.insert(uri.clone(), Rc::new(Source::new(&uri, text, true, None, &self.entities)));
        self.names.insert(uri.clone(), name.to_owned());
        self.look_around(&uri);
        self.read_parts(vec![uri]);
    }

    /// Forgets the text of an editor, and yields the URI that the document had.
    pub fn close(&mut self, name: &str) -> String {
        // The file can have another name by now.
        let known = self.names.iter().find(|(_, n)| *n == name).map(|(uri, _)| uri.clone());
        let uri = known.unwrap_or_else(|| normalized(name));
        self.sources.remove(&uri);
        self.names.remove(&uri);
        self.entities.set(&uri, None);
        uri
    }

    /// The documents that can have a DTD or entities, which have changed: they are parsed again.
    pub fn with_entities(&self) -> Vec<String> {
        let found = self.sources.values().filter(|s| s.language != Language::Entity);
        let found = found.filter(|source| source.text.as_str().contains("<!DOCTYPE"));
        found.inspect(|source| _ = source.parsed.take()).map(|source| source.uri.clone()).collect()
    }

    /// The open documents.
    pub fn open_documents(&self) -> Vec<Rc<Source>> {
        self.names.keys().filter_map(|uri| self.sources.get(uri).cloned()).collect()
    }

    /// How the editor calls a document.
    pub fn name(&self, uri: &str) -> String {
        self.names.get(uri).cloned().unwrap_or_else(|| uri.to_owned())
    }

    /// Looks at the files again that could have changed.
    pub fn refresh(&mut self) {
        self.sources.retain(|_, source| source.is_open);
        // They can have entities in files.
        self.sources.values().for_each(|source| _ = source.parsed.take());
        self.seen.clear();
        let open: Vec<String> = self.names.keys().cloned().collect();
        open.iter().for_each(|uri| self.look_around(uri));
        self.read_parts(open);
    }

    /// Finds the programs in the folder of a document, since one of them could be what the document is a part of.
    fn look_around(&mut self, uri: &str) {
        let Some(path) = uri::file_uri_to_path(uri).map(PathBuf::from) else { return };
        let folder = self.folders.iter().find(|f| path.starts_with(f)).cloned();
        let (folder, depth) = match (folder, path.parent()) {
            (Some(folder), _) => (folder, MAX_DEPTH),
            (None, Some(parent)) => (parent.to_owned(), 0),
            (None, None) => return,
        };
        if !self.seen.insert(folder.clone()) {
            return;
        }
        let mut files = Vec::new();
        collect(&folder, depth, &mut files);
        self.read_parts(files.iter().map(|file| uri::file_path_to_uri(&file.display().to_string())).collect());
    }

    /// Reads documents and everything that they are made of, so that it is known what is a part of them.
    fn read_parts(&mut self, mut open: Vec<String>) {
        let mut seen = HashSet::new();
        while let Some(uri) = open.pop() {
            if let Some(source) = self.source(&uri).filter(|_| seen.insert(uri)) {
                open.extend(source.parts.iter().filter(|part| !seen.contains(*part)).cloned());
            }
        }
    }

    /// A document, from the editor or its file. One that is gone is forgotten.
    pub fn source(&mut self, uri: &str) -> Option<Rc<Source>> {
        if let Some(source) = self.sources.get(uri).filter(|s| s.is_open) {
            return Some(Rc::clone(source));
        }
        let source = self.read_again(uri);
        if source.is_none() {
            self.sources.remove(uri);
        }
        source
    }

    fn read_again(&mut self, uri: &str) -> Option<Rc<Source>> {
        let path = uri::file_uri_to_path(uri)?;
        let data = std::fs::metadata(&path).ok().filter(|data| data.is_file() && data.len() <= MAX_BYTES)?;
        let version = data.modified().ok().map(|time| (time, data.len()));
        if let Some(source) = self.sources.get(uri).filter(|s| s.version == version && version.is_some()) {
            return Some(Rc::clone(source));
        }
        let bytes = std::fs::read(&path).ok()?;
        let text = nimloth::editor::decode_document(&bytes);
        let text = text.unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned());
        let source = Rc::new(Source::new(uri, text, false, version, &self.entities));
        self.sources.insert(uri.to_owned(), Rc::clone(&source));
        Some(source)
    }

    /// The document with everything that it is made of.
    pub fn closure(&mut self, uri: &str) -> Vec<Rc<Source>> {
        self.reach(uri).0
    }

    /// The same, and the URIs of all these documents, also of those that are not there.
    pub fn reach(&mut self, uri: &str) -> (Vec<Rc<Source>>, HashSet<String>) {
        let mut seen = HashSet::from([uri.to_owned()]);
        let mut open = vec![uri.to_owned()];
        let mut all = Vec::new();
        while let Some(uri) = open.pop() {
            let Some(source) = self.source(&uri) else { continue };
            open.extend(source.parts.iter().filter(|part| seen.insert((*part).clone())).cloned());
            all.push(source);
        }
        (all, seen)
    }

    /// Whether a program depends on one of the documents, because it is made of it or uses it.
    pub fn depends_on(&mut self, main: &str, changed: &BTreeSet<String>) -> bool {
        let (parts, mut needed) = self.reach(main);
        let uses: BTreeSet<String> = parts.iter().flat_map(|part| part.uses.clone()).collect();
        for uri in uses {
            needed.extend(self.reach(&uri).1);
        }
        if parts.iter().any(|part| part.language == Language::Xslt) && self.uses_packages(main) {
            // Each stylesheet can have been one of them before it was changed, or a part of one.
            let is_one = |uri: &String| self.source(uri).is_none_or(|source| source.language == Language::Xslt);
            if changed.iter().any(is_one) {
                return true;
            }
        }
        changed.iter().any(|uri| needed.contains(uri))
    }

    /// Whether there is a file that is too large to be read here.
    pub fn is_too_large(uri: &str) -> bool {
        let data = uri::file_uri_to_path(uri).and_then(|path| std::fs::metadata(path).ok());
        data.is_some_and(|data| data.is_file() && data.len() > MAX_BYTES)
    }

    /// Whether a stylesheet uses packages. That can also be in a module that it includes (XTSE3008).
    fn uses_packages(&mut self, main: &str) -> bool {
        let uses = |part: &Rc<Source>| (0..part.scan.elements.len()).any(|i| is_named(part, i, "use-package"));
        self.closure(main).iter().any(uses)
    }

    /// The packages near a stylesheet, if it uses any.
    pub fn packages(&mut self, main: &str) -> Vec<Rc<Source>> {
        if !self.uses_packages(main) {
            return Vec::new();
        }
        let others = self.sources.values().filter(|s| s.language == Language::Xslt && s.uri != main);
        let mut found: Vec<_> = others.filter(|s| is_named(s, 0, "package")).cloned().collect();
        found.sort_by(|a, b| a.uri.cmp(&b.uri));
        found
    }

    /// The program that a document is a part of, which can be the document itself. Of several, one that is open comes
    /// first.
    pub fn main_of(&self, uri: &str) -> String {
        let Some(source) = self.sources.get(uri) else { return uri.to_owned() };
        if matches!(source.language, Language::XQuery | Language::Xml | Language::Entity) {
            return uri.to_owned();
        }
        let mut users: HashMap<&str, Vec<&str>> = HashMap::new();
        for user in self.sources.values().filter(|s| s.language == source.language) {
            for part in &user.parts {
                users.entry(part).or_default().push(&user.uri);
            }
        }
        let mut seen = HashSet::from([uri]);
        let mut open = vec![uri];
        let mut mains = BTreeSet::new();
        while let Some(uri) = open.pop() {
            match users.get(uri) {
                Some(users) => open.extend(users.iter().filter(|u| seen.insert(u))),
                None => _ = mains.insert((!self.names.contains_key(uri), uri)),
            }
        }
        mains.first().map_or(uri, |(_, main)| main).to_owned()
    }
}

fn is_named(source: &Source, element: usize, name: &str) -> bool {
    split(source.scan.name(element)).1 == name
}

/// The programs and schemas below a folder.
fn collect(folder: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut inner = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if is_folder {
            if !name.starts_with('.') && !matches!(name.as_str(), "node_modules" | "target") {
                inner.push(entry.path());
            }
        } else if name.rsplit_once('.').is_some_and(|(_, e)| matches!(e, "xsl" | "xslt" | "sch" | "xsd")) {
            if files.len() >= MAX_FILES {
                return;
            }
            files.push(entry.path());
        }
    }
    if depth > 0 {
        for folder in inner {
            collect(&folder, depth - 1, files);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_file_has_one_uri() {
        if cfg!(windows) {
            assert_eq!(normalized("file:///d%3A/a%20b/c.xsl"), normalized("file:///D:/a b/c.xsl"));
        }
        assert_eq!(normalized("file:///a/b/../c.xsl"), "file:///a/c.xsl");
        assert_eq!(normalized("untitled:1"), "untitled:1");
        // Folders with a short name, or that are links.
        assert_eq!(with_letters_of("C:/USERS~1/t/case.xsl", "//?/C:/Users X/T/Case.xsl"), "C:/USERS~1/T/Case.xsl");
        assert_eq!(with_letters_of("c:/a/b.xsl", "//?/C:/A/b.xsl"), "C:/A/b.xsl");
        assert_eq!(with_letters_of("C:/a/link.xsl", "//?/C:/a/Other.xsl"), "C:/a/link.xsl");
    }

    #[test]
    fn languages_and_references() {
        let language =
            |uri: &str, text: &str| Source::new(uri, text.to_owned(), true, None, &Entities::default()).language;
        assert_eq!(language("file:///a.xml", &format!("<x:transform xmlns:x='{XSL}'/>")), Language::Xslt);
        assert_eq!(language("file:///a.xml", &format!("<schema xmlns='{XSD}'/>")), Language::Xsd);
        assert_eq!(language("untitled:a", &format!("<schema xmlns='{SCH}'/>")), Language::Schematron);
        assert_eq!(language("file:///a.xsl", ""), Language::Xslt);
        assert_eq!(language("file:///a.xqm", "<a/>"), Language::XQuery);
        assert_eq!(language("file:///a.xml", "<a/>"), Language::Xml);
        let scan = Scan::new(
            "<?xml-model href='r.sch'?><a xmlns:i='http://www.w3.org/2001/XMLSchema-instance' \
             i:schemaLocation='u a.xsd v b.xsd' i:noNamespaceSchemaLocation='c.xsd'/>",
        );
        let schemas = schemas_of(&scan);
        assert_eq!(schemas.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(), ["r.sch", "a.xsd", "b.xsd", "c.xsd"]);
        assert!(schemas[0].0 && !schemas[1].0);
        assert_eq!(module_locations("import module 'u' at 'a.xqm', \"b.xqm\"; 1"), ["a.xqm", "b.xqm"]);
    }
}
