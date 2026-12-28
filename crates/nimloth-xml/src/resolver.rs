//! Access to external entities.

use std::io::Read;
use std::path::{Path, PathBuf};

use nimloth_xdm::uri::{after_file_scheme, file_uri_to_path};
use nimloth_xdm::{Error, NimlothCode, Result};

/// Loads external entities: external DTD subsets, parameter entities and
/// general entities that a document refers to.
///
/// Nimloth never accesses external entities unless the host supplies a
/// resolver in [`ParseOptions`](crate::ParseOptions). The identifiers come
/// from the document: a resolver for documents from others must decide
/// itself what they may read. [`FileResolver`] is restricted to a directory.
pub trait ResourceResolver: Send + Sync {
    /// Returns the bytes of the entity with the system identifier `uri`
    /// (resolved against the base URI of its declaration if that is
    /// absolute) and, if the declaration has one, the public identifier.
    /// `None` leaves the entity unread.
    ///
    /// # Errors
    ///
    /// An error ends parsing.
    fn load(&self, uri: &str, public_id: Option<&str>) -> Result<Option<Vec<u8>>>;
}

/// Reads external entities from the files below one directory.
///
/// Files elsewhere are refused, also when a symbolic link leads there.
/// Entities whose identifier is not a `file:` URI stay unread.
#[derive(Clone, Debug)]
pub struct FileResolver {
    root: PathBuf,
    max_bytes: u64,
}

impl FileResolver {
    /// A resolver for the files below `directory`.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0004` if it is not an accessible directory.
    pub fn new(directory: impl AsRef<Path>) -> Result<Self> {
        let directory = directory.as_ref();
        let fail = |why: String| {
            Error::nimloth(NimlothCode::Resource, format!("cannot use the directory {}: {why}", directory.display()))
        };
        let root = directory.canonicalize().map_err(|e| fail(e.to_string()))?;
        if !root.is_dir() {
            return Err(fail("not a directory".to_owned()));
        }
        Ok(Self { root, max_bytes: 16 * 1024 * 1024 })
    }

    /// Sets the size of the largest file that is read (16 MiB by default).
    #[must_use]
    pub fn max_bytes(mut self, bytes: u64) -> Self {
        self.max_bytes = bytes;
        self
    }
}

impl ResourceResolver for FileResolver {
    fn load(&self, uri: &str, _: Option<&str>) -> Result<Option<Vec<u8>>> {
        if after_file_scheme(uri).is_none() {
            return Ok(None);
        }
        let fail = |why: &str| Error::nimloth(NimlothCode::Resource, format!("cannot read the entity '{uri}': {why}"));
        // The same message for all of them: it must not tell which files
        // exist outside of the directory.
        let refused = || fail("there is no such file in the permitted directory");
        let path = file_uri_to_path(uri).ok_or_else(refused)?;
        let path = Path::new(&path).canonicalize().map_err(|_| refused())?;
        if !path.starts_with(&self.root) || !path.is_file() {
            return Err(refused());
        }
        let file = std::fs::File::open(&path).map_err(|e| fail(&e.to_string()))?;
        let mut bytes = Vec::new();
        file.take(self.max_bytes.saturating_add(1)).read_to_end(&mut bytes).map_err(|e| fail(&e.to_string()))?;
        if bytes.len() as u64 > self.max_bytes {
            return Err(Error::limit(format!("the entity '{uri}' is larger than {} bytes", self.max_bytes)));
        }
        Ok(Some(bytes))
    }
}
