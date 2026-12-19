//! Expanded qualified names.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// An expanded QName: an optional namespace URI, a local name and the
/// prefix it was written with.
///
/// Equality and hashing consider only the namespace URI and the local name,
/// as required by XDM (the prefix is retained for serialization only).
/// The zero-length namespace URI is normalized to "no namespace".
#[derive(Clone)]
pub struct QName {
    prefix: Option<Arc<str>>,
    namespace: Option<Arc<str>>,
    local: Arc<str>,
}

impl QName {
    /// A name in no namespace and without a prefix.
    pub fn local(local: &str) -> Self {
        Self::new(None, local)
    }

    /// A name in `namespace` without a prefix.
    pub fn new(namespace: Option<&str>, local: &str) -> Self {
        Self::with_prefix(None, namespace, local)
    }

    /// A name with an explicit prefix.
    pub fn with_prefix(prefix: Option<&str>, namespace: Option<&str>, local: &str) -> Self {
        Self {
            prefix: prefix.filter(|p| !p.is_empty()).map(Arc::from),
            namespace: namespace.filter(|n| !n.is_empty()).map(Arc::from),
            local: Arc::from(local),
        }
    }

    /// The namespace URI, `None` when the name is in no namespace.
    pub fn namespace(&self) -> Option<&str> {
        self.namespace.as_deref()
    }

    /// The local part.
    pub fn local_name(&self) -> &str {
        &self.local
    }

    /// The prefix, if any.
    pub fn prefix(&self) -> Option<&str> {
        self.prefix.as_deref()
    }

    /// Whether this name has the given namespace URI and local name.
    pub fn is(&self, namespace: Option<&str>, local: &str) -> bool {
        self.namespace() == namespace.filter(|n| !n.is_empty()) && self.local_name() == local
    }

    /// Whether the text of both names is the same memory, as for nodes of one document. Names for which
    /// this is false can be equal.
    pub fn is_same_memory(&self, other: &QName) -> bool {
        let namespaces = match (&self.namespace, &other.namespace) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        namespaces && Arc::ptr_eq(&self.local, &other.local)
    }

    /// A number for the memory of the local name, for tables of names with
    /// [`is_same_memory`](Self::is_same_memory).
    pub fn memory(&self) -> usize {
        self.local.as_ptr().addr()
    }

    /// The URI-qualified form `Q{uri}local`.
    pub fn eqname(&self) -> String {
        format!("Q{{{}}}{}", self.namespace().unwrap_or(""), self.local)
    }

    /// The name for messages: `local` without a namespace, the usual prefix
    /// for the standard function and schema namespaces, else `Q{uri}local`.
    pub fn readable(&self) -> String {
        use crate::namespaces as ns;
        let prefix = match self.namespace() {
            None => return self.local.to_string(),
            Some(ns::FN) => "fn",
            Some(ns::XS) => "xs",
            Some(ns::MATH) => "math",
            Some(ns::MAP) => "map",
            Some(ns::ARRAY) => "array",
            Some(_) => return self.eqname(),
        };
        format!("{prefix}:{}", self.local)
    }

    /// The lexical form `prefix:local` (or `local`).
    pub fn lexical(&self) -> String {
        match &self.prefix {
            Some(p) => format!("{p}:{}", self.local),
            None => self.local.to_string(),
        }
    }
}

impl PartialEq for QName {
    fn eq(&self, other: &Self) -> bool {
        self.local == other.local && self.namespace == other.namespace
    }
}

impl Eq for QName {}

impl Hash for QName {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.namespace.hash(state);
        self.local.hash(state);
    }
}

impl fmt::Display for QName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.prefix {
            Some(p) => write!(f, "{p}:{}", self.local),
            None => f.write_str(&self.local),
        }
    }
}

impl fmt::Debug for QName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.eqname())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equality_ignores_prefix() {
        let a = QName::with_prefix(Some("a"), Some("urn:x"), "n");
        let b = QName::with_prefix(Some("b"), Some("urn:x"), "n");
        assert_eq!(a, b);
        assert_eq!(a.lexical(), "a:n");
        assert_eq!(a.eqname(), "Q{urn:x}n");
        assert_ne!(a, QName::local("n"));
        assert_eq!(QName::new(Some(""), "n"), QName::local("n"));
    }
}
