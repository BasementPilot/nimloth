//! Wildcards (XSD 1.1 Part 1 §3.10).

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use nimloth_xdm::QName;

/// A namespace name; `None` is "absent" (no namespace).
pub(crate) type Namespace = Option<Arc<str>>;

/// The namespaces a wildcard allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NamespaceSet {
    /// Every namespace.
    Any,
    /// Every namespace except these.
    Not(BTreeSet<Namespace>),
    /// Exactly these.
    Only(BTreeSet<Namespace>),
}

impl NamespaceSet {
    fn not(set: BTreeSet<Namespace>) -> Self {
        if set.is_empty() { NamespaceSet::Any } else { NamespaceSet::Not(set) }
    }

    pub(crate) fn allows(&self, namespace: Option<&str>) -> bool {
        let contains = |set: &BTreeSet<Namespace>| set.iter().any(|n| n.as_deref() == namespace);
        match self {
            NamespaceSet::Any => true,
            NamespaceSet::Not(set) => !contains(set),
            NamespaceSet::Only(set) => contains(set),
        }
    }

    /// Wildcard intersection (§3.10.6.4).
    pub(crate) fn intersect(&self, other: &NamespaceSet) -> NamespaceSet {
        use NamespaceSet::*;
        match (self, other) {
            (Any, x) | (x, Any) => x.clone(),
            (Not(a), Not(b)) => Not(a.union(b).cloned().collect()),
            (Only(a), Only(b)) => Only(a.intersection(b).cloned().collect()),
            (Only(a), Not(b)) | (Not(b), Only(a)) => Only(a.difference(b).cloned().collect()),
        }
    }

    /// Wildcard union (§3.10.6.3).
    pub(crate) fn union(&self, other: &NamespaceSet) -> NamespaceSet {
        use NamespaceSet::*;
        match (self, other) {
            (Any, _) | (_, Any) => Any,
            (Not(a), Not(b)) => NamespaceSet::not(a.intersection(b).cloned().collect()),
            (Only(a), Only(b)) => Only(a.union(b).cloned().collect()),
            (Only(a), Not(b)) | (Not(b), Only(a)) => NamespaceSet::not(b.difference(a).cloned().collect()),
        }
    }

    /// All other namespaces.
    pub(crate) fn complement(&self) -> NamespaceSet {
        match self {
            NamespaceSet::Any => NamespaceSet::Only(BTreeSet::new()),
            NamespaceSet::Not(set) => NamespaceSet::Only(set.clone()),
            NamespaceSet::Only(set) => NamespaceSet::not(set.clone()),
        }
    }

    fn is_subset(&self, other: &NamespaceSet) -> bool {
        use NamespaceSet::*;
        match (self, other) {
            (_, Any) => true,
            (Any, _) => false,
            (Not(a), Not(b)) => b.is_subset(a),
            (Only(a), Only(b)) => a.is_subset(b),
            (Only(a), Not(b)) => a.is_disjoint(b),
            (Not(_), Only(_)) => false,
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, NamespaceSet::Only(s) if s.is_empty())
    }

    /// The namespaces named by the constraint.
    pub(crate) fn mentioned(&self) -> impl Iterator<Item = &Namespace> {
        match self {
            NamespaceSet::Any => None,
            NamespaceSet::Not(s) | NamespaceSet::Only(s) => Some(s.iter()),
        }
        .into_iter()
        .flatten()
    }
}

/// The intersection of many wildcards one after the other, in as much time as they have names.
#[derive(Default)]
pub(crate) struct Intersection {
    wildcard: Option<Wildcard>,
    /// Whether it is that of two wildcards or more. A single one stays as it is.
    is_new: bool,
    /// The names that it excludes, once there are two wildcards.
    names: HashSet<QName>,
}

impl Intersection {
    pub(crate) fn add(&mut self, other: &Wildcard) {
        let Some(known) = &mut self.wildcard else {
            self.wildcard = Some(other.clone());
            return;
        };
        if !std::mem::replace(&mut self.is_new, true) {
            self.names.extend(known.not_names.iter().cloned());
        }
        for name in &other.not_names {
            if self.names.insert(name.clone()) {
                known.not_names.push(name.clone());
            }
        }
        match (&mut known.namespaces, &other.namespaces) {
            (NamespaceSet::Not(a), NamespaceSet::Not(b)) => a.extend(b.iter().cloned()),
            (namespaces, other) => *namespaces = namespaces.intersect(other),
        }
        known.not_defined |= other.not_defined;
        known.not_sibling |= other.not_sibling;
    }

    pub(crate) fn finish(self) -> Option<Wildcard> {
        let mut wildcard = self.wildcard?;
        if self.is_new {
            let Wildcard { namespaces, not_names, .. } = &mut wildcard;
            not_names.retain(|n| namespaces.allows(n.namespace()));
        }
        Some(wildcard)
    }
}

/// How items matched by a wildcard are validated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Process {
    Skip,
    Lax,
    Strict,
}

/// A wildcard: `xs:any`, `xs:anyAttribute` or the wildcard of open content.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Wildcard {
    pub namespaces: NamespaceSet,
    /// Names excluded by `notQName`.
    pub not_names: Vec<QName>,
    /// `notQName="##defined"`
    pub not_defined: bool,
    /// `notQName="##definedSibling"`
    pub not_sibling: bool,
    pub process: Process,
}

impl Wildcard {
    /// The wildcard of `xs:anyType`.
    pub(crate) fn any(process: Process) -> Self {
        Wildcard {
            namespaces: NamespaceSet::Any,
            not_names: Vec::new(),
            not_defined: false,
            not_sibling: false,
            process,
        }
    }

    /// Wildcard allows expanded name (§3.10.4.2), given whether the name
    /// has a global declaration. Sibling names are part of `not_names`.
    pub(crate) fn allows(&self, name: &QName, is_defined: impl FnOnce() -> bool) -> bool {
        self.namespaces.allows(name.namespace())
            && !self.not_names.contains(name)
            && !(self.not_defined && is_defined())
    }

    pub(crate) fn union(&self, other: &Wildcard) -> Wildcard {
        let excluded = |w: &Wildcard, n: &QName| !w.namespaces.allows(n.namespace()) || w.not_names.contains(n);
        let mut not_names: Vec<QName> = Vec::new();
        for n in self.not_names.iter().chain(&other.not_names) {
            if excluded(self, n) && excluded(other, n) && !not_names.contains(n) {
                not_names.push(n.clone());
            }
        }
        Wildcard {
            namespaces: self.namespaces.union(&other.namespaces),
            not_names,
            not_defined: self.not_defined && other.not_defined,
            not_sibling: self.not_sibling && other.not_sibling,
            process: self.process,
        }
    }

    /// Wildcard subset (§3.10.6.2).
    pub(crate) fn is_subset(&self, other: &Wildcard) -> bool {
        self.namespaces.is_subset(&other.namespaces)
            && other.not_names.iter().all(|n| !self.namespaces.allows(n.namespace()) || self.not_names.contains(n))
            && (!other.not_defined || self.not_defined)
            && (!other.not_sibling || self.not_sibling)
    }

    /// Whether some name is allowed by both. Every namespace has infinitely
    /// many names, so excluded names cannot make the overlap empty.
    pub(crate) fn overlaps(&self, other: &Wildcard) -> bool {
        !self.namespaces.intersect(&other.namespaces).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<Namespace> {
        names.iter().map(|n| (!n.is_empty()).then(|| Arc::from(*n))).collect()
    }

    #[test]
    fn namespace_algebra() {
        use NamespaceSet::*;
        let (a, b) = (Only(set(&["a", ""])), Not(set(&["a"])));
        assert_eq!(a.intersect(&b), Only(set(&[""])));
        assert_eq!(a.union(&b), Any);
        assert_eq!(Not(set(&["a", "b"])).union(&Not(set(&["b", "c"]))), Not(set(&["b"])));
        assert_eq!(Not(set(&["a"])).union(&Not(set(&["c"]))), Any);
        assert!(Only(set(&["b"])).is_subset(&b) && !a.is_subset(&b));
        assert!(Not(set(&["a", "b"])).is_subset(&b) && !Any.is_subset(&b));
        assert!(a.allows(None) && a.allows(Some("a")) && !a.allows(Some("b")));
    }

    #[test]
    fn excluded_names() {
        let n = |l: &str| QName::new(Some("a"), l);
        let mut x = Wildcard::any(Process::Lax);
        x.not_names = vec![n("p"), n("q")];
        let mut y = Wildcard::any(Process::Lax);
        y.not_names = vec![n("q")];
        assert_eq!(x.union(&y).not_names, vec![n("q")]);
        let all = |wildcards: &[&Wildcard]| {
            let mut found = Intersection::default();
            wildcards.iter().for_each(|w| found.add(w));
            found.finish()
        };
        assert_eq!(all(&[]), None);
        assert_eq!(all(&[&x, &y]).unwrap(), x);
        assert_eq!(all(&[&y, &x]).unwrap().not_names, vec![n("q"), n("p")]);
        // Names in namespaces that are ruled out anyway go, but not from a single wildcard.
        let mut z = Wildcard::any(Process::Strict);
        (z.namespaces, z.not_names) = (NamespaceSet::Not(set(&["a"])), vec![n("r"), QName::new(Some("b"), "s")]);
        assert_eq!(all(&[&z]).unwrap(), z);
        let found = all(&[&x, &z, &y]).unwrap();
        assert_eq!(found.not_names, vec![QName::new(Some("b"), "s")]);
        assert_eq!((found.namespaces, found.process), (NamespaceSet::Not(set(&["a"])), Process::Lax));
        let mut other = Wildcard::any(Process::Lax);
        (other.namespaces, other.not_defined) = (NamespaceSet::Not(set(&["c"])), true);
        let found = all(&[&z, &other]).unwrap();
        assert_eq!((found.namespaces, found.not_defined), (NamespaceSet::Not(set(&["a", "c"])), true));
        other.namespaces = NamespaceSet::Only(set(&["a", "d"]));
        assert_eq!(all(&[&z, &other]).unwrap().namespaces, NamespaceSet::Only(set(&["d"])));
        assert!(x.is_subset(&y) && !y.is_subset(&x));
        assert!(!x.allows(&n("p"), || false) && x.allows(&n("r"), || true));
    }
}
