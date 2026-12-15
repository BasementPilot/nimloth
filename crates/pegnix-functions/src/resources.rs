//! External resources available to `fn:doc`, `fn:unparsed-text`,
//! `fn:collection` and friends (F&O 3.1 §14.6, §14.8).
//!
//! Pegnix never touches the file system, the network or the process
//! environment unless the host opts in: documents, text resources and
//! collections are registered explicitly, `file:` URIs are read only when
//! [`Resources::allow_file_access`] is enabled, and environment variables
//! are visible only when the host supplies them.

use std::collections::HashMap;

use pegnix_xdm::{Document, Error, Item, Result};

/// The resources of a dynamic context.
#[derive(Clone, Default)]
pub struct Resources {
    documents: HashMap<String, Document>,
    texts: HashMap<String, Vec<u8>>,
    collections: HashMap<Option<String>, Vec<Item>>,
    uri_collections: HashMap<Option<String>, Vec<String>>,
    file_access: bool,
    environment: Vec<(String, String)>,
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
    pub fn document(&self, uri: &str) -> Option<pegnix_xdm::Node> {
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
        if self.file_access {
            if let Some(path) = file_path(uri) {
                return Some(std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}")));
            }
        }
        None
    }

    /// A collection: a registered one or, with file access, a directory
    /// (`file:` URI ending in `/`) whose files are parsed as XML.
    pub fn collection(&self, uri: Option<&str>) -> Option<Result<Vec<Item>>> {
        if let Some(items) = self.collections.get(&uri.map(str::to_owned)) {
            return Some(Ok(items.clone()));
        }
        let uri = uri.filter(|u| self.file_access && u.ends_with('/'))?;
        let dir = file_path(uri)?;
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
                    let options = pegnix_xml::ParseOptions {
                        document_uri: Some(file_uri),
                        ..pegnix_xml::ParseOptions::default()
                    };
                    pegnix_xml::parse_document(&bytes, &options)
                        .map_err(|e| Error::new("FODC0002", format!("{name} is not well-formed XML: {}", e.message())))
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

/// The file-system path of a `file:` URI (percent-decoded). Only local
/// absolute paths are accepted: a host name, or a path that Windows would
/// take for a network share or device (`//server/share`), would turn a
/// file access into a network access.
fn file_path(uri: &str) -> Option<String> {
    let path = decode_file_path(uri)?;
    let separator = |b: &u8| matches!(b, b'/' | b'\\');
    let bytes = path.as_bytes();
    if bytes.contains(&0) || (bytes.first().is_some_and(separator) && bytes.get(1).is_some_and(separator)) {
        return None;
    }
    Some(path)
}

fn decode_file_path(uri: &str) -> Option<String> {
    let rest = match uri.strip_prefix("file://") {
        Some(rest) => rest.strip_prefix("localhost").filter(|r| r.starts_with('/')).unwrap_or(rest),
        None => uri.strip_prefix("file:")?,
    };
    if !rest.starts_with('/') {
        return None;
    }
    // `file:///C:/x` → `C:/x` on Windows; keep the leading slash elsewhere.
    let rest = match rest.as_bytes() {
        [b'/', d, b':', ..] if d.is_ascii_alphabetic() => &rest[1..],
        _ => rest,
    };
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Decodes a text resource (F&O 3.1 §14.6.5): `encoding` is used if given;
/// otherwise a byte order mark, then UTF-8. Supported encodings are UTF-8,
/// UTF-16 (LE/BE), ISO-8859-1 and US-ASCII. Undecodable octets raise
/// `FOUT1190`, or `FOUT1200` when the encoding had to be assumed;
/// characters that XML does not permit raise `FOUT1190`.
pub(crate) fn decode_text(bytes: &[u8], encoding: Option<&str>) -> Result<String> {
    let code = if encoding.is_some() { "FOUT1190" } else { "FOUT1200" };
    let bad = |m: &str| Error::new(code, m.to_owned());
    let requested = encoding.map(|e| e.trim().to_ascii_uppercase());
    let utf16 = requested.as_deref().is_none_or(|e| e.starts_with("UTF-16"));
    let utf8 = requested.as_deref().is_none_or(|e| matches!(e, "UTF-8" | "UTF8"));
    let (bytes, encoding) = match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] if utf8 => (rest, "UTF-8".to_owned()),
        [0xFF, 0xFE, rest @ ..] if utf16 => (rest, "UTF-16LE".to_owned()),
        [0xFE, 0xFF, rest @ ..] if utf16 => (rest, "UTF-16BE".to_owned()),
        _ => (bytes, requested.unwrap_or_else(|| "UTF-8".to_owned())),
    };
    let text = match encoding.replace('_', "-").as_str() {
        "UTF-8" | "UTF8" => String::from_utf8(bytes.to_vec()).map_err(|_| bad("the resource is not valid UTF-8"))?,
        "UTF-16" | "UTF-16BE" | "UTF-16LE" => {
            if bytes.len() % 2 != 0 {
                return Err(bad("the resource is not valid UTF-16"));
            }
            let little = encoding.ends_with("LE");
            let units: Vec<u16> = bytes
                .chunks(2)
                .map(|c| if little { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
                .collect();
            String::from_utf16(&units).map_err(|_| bad("the resource is not valid UTF-16"))?
        }
        "ISO-8859-1" | "LATIN1" | "ISO-LATIN-1" => bytes.iter().map(|b| char::from(*b)).collect(),
        "US-ASCII" | "ASCII" => {
            if bytes.iter().any(|b| *b > 0x7F) {
                return Err(bad("the resource is not valid US-ASCII"));
            }
            bytes.iter().map(|b| char::from(*b)).collect()
        }
        other => return Err(bad(&format!("unsupported encoding {other}"))),
    };
    if let Some(c) = text.chars().find(|c| !pegnix_xdm::chars::is_xml_char(*c)) {
        return Err(Error::new(
            "FOUT1190",
            format!("the resource contains the non-XML character U+{:04X}", u32::from(c)),
        ));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_paths() {
        assert_eq!(file_path("file:///C:/a%20b/c.txt").as_deref(), Some("C:/a b/c.txt"));
        assert_eq!(file_path("file:///tmp/x").as_deref(), Some("/tmp/x"));
        assert_eq!(file_path("file:/tmp/x").as_deref(), Some("/tmp/x"));
        assert_eq!(file_path("file://localhost/tmp/x").as_deref(), Some("/tmp/x"));
        for rejected in [
            "http://x/y",
            "file://server/share/x",
            "file:////server/share/x",
            "file:///%5Cserver%5Cshare",
            "file:///%2Fserver/share",
            "file:relative",
            "file:///tmp/x%00.txt",
        ] {
            assert_eq!(file_path(rejected), None, "{rejected}");
        }
    }

    #[test]
    fn decoding() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFabc", None).unwrap(), "abc");
        assert_eq!(decode_text(b"\xFF\xFEa\x00", None).unwrap(), "a");
        assert_eq!(decode_text(b"\xE9", Some("iso-8859-1")).unwrap(), "\u{e9}");
        assert!(decode_text(b"\xE9", None).unwrap_err().is("FOUT1200"));
        // An explicit encoding wins over a byte order mark.
        assert!(decode_text(b"\xFF\xFEa\x00", Some("utf-8")).unwrap_err().is("FOUT1190"));
        assert_eq!(decode_text(b"\xFF\xFEa\x00", Some("utf-16")).unwrap(), "a");
        assert!(decode_text(b"a", Some("EBCDIC")).unwrap_err().is("FOUT1190"));
        assert!(decode_text(b"\x01", None).unwrap_err().is("FOUT1190"));
    }
}
