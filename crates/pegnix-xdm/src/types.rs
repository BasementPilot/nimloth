//! Sequence types (XPath 3.1 §2.5.4) and their matching rules (§2.5.5).
//!
//! Pegnix is not schema-aware: every element is annotated `xs:untyped` and
//! every attribute `xs:untypedAtomic`, which determines how the type-name
//! parts of `element()`/`attribute()` tests match.

use std::fmt;
use std::sync::Arc;

use crate::atomic::AtomicType;
use crate::item::Item;
use crate::namespaces;
use crate::node::{Node, NodeKind};
use crate::qname::QName;
use crate::sequence::Sequence;

/// An occurrence indicator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Occurrence {
    /// Exactly one.
    One,
    /// `?`
    Optional,
    /// `*`
    ZeroOrMore,
    /// `+`
    OneOrMore,
}

impl Occurrence {
    /// Whether a sequence of `n` items satisfies the indicator.
    pub fn allows(self, n: usize) -> bool {
        match self {
            Occurrence::One => n == 1,
            Occurrence::Optional => n <= 1,
            Occurrence::ZeroOrMore => true,
            Occurrence::OneOrMore => n >= 1,
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Occurrence::One => "",
            Occurrence::Optional => "?",
            Occurrence::ZeroOrMore => "*",
            Occurrence::OneOrMore => "+",
        }
    }
}

/// A name constraint in an `element()` or `attribute()` test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeNameTest {
    /// Required name; `None` is the wildcard `*`.
    pub name: Option<QName>,
    /// Required type annotation, if any.
    pub type_name: Option<QName>,
    /// Whether `?` (nillable) was specified after the type name.
    pub nillable: bool,
}

/// A kind test (XPath 3.1 §2.5.5.3 and following).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KindTest {
    /// `node()`
    AnyNode,
    /// `document-node()` optionally constraining the document element.
    Document(Option<Box<KindTest>>),
    /// `element(...)`
    Element(NodeNameTest),
    /// `attribute(...)`
    Attribute(NodeNameTest),
    /// `text()`
    Text,
    /// `comment()`
    Comment,
    /// `processing-instruction(...)` with an optional target name.
    ProcessingInstruction(Option<Arc<str>>),
    /// `namespace-node()`
    NamespaceNode,
}

impl KindTest {
    /// Whether `node` satisfies the kind test.
    pub fn matches(&self, node: &Node) -> bool {
        match self {
            KindTest::AnyNode => true,
            KindTest::Text => node.kind() == NodeKind::Text,
            KindTest::Comment => node.kind() == NodeKind::Comment,
            KindTest::NamespaceNode => node.kind() == NodeKind::Namespace,
            KindTest::ProcessingInstruction(target) => {
                node.kind() == NodeKind::ProcessingInstruction
                    && target.as_deref().is_none_or(|t| node.name().is_some_and(|n| n.local_name() == t))
            }
            KindTest::Document(inner) => {
                if node.kind() != NodeKind::Document {
                    return false;
                }
                match inner {
                    None => true,
                    Some(test) => {
                        // Exactly one element child, no text children.
                        let mut elements = node.children().filter(|c| c.kind() == NodeKind::Element);
                        let has_text = node.children().any(|c| c.kind() == NodeKind::Text);
                        match (elements.next(), elements.next()) {
                            (Some(e), None) if !has_text => test.matches(&e),
                            _ => false,
                        }
                    }
                }
            }
            KindTest::Element(test) => {
                node.kind() == NodeKind::Element
                    && name_matches(test, node)
                    && test.type_name.as_ref().is_none_or(untyped_element_matches)
            }
            KindTest::Attribute(test) => {
                node.kind() == NodeKind::Attribute
                    && name_matches(test, node)
                    && test.type_name.as_ref().is_none_or(untyped_attribute_matches)
            }
        }
    }
}

fn name_matches(test: &NodeNameTest, node: &Node) -> bool {
    match (&test.name, node.name()) {
        (None, _) => true,
        (Some(required), Some(actual)) => required == actual,
        (Some(_), None) => false,
    }
}

fn is_xs(name: &QName, locals: &[&str]) -> bool {
    name.namespace() == Some(namespaces::XS) && locals.contains(&name.local_name())
}

/// An untyped element (`xs:untyped`) matches type names it derives from.
fn untyped_element_matches(type_name: &QName) -> bool {
    is_xs(type_name, &["untyped", "anyType"])
}

/// An untyped attribute (`xs:untypedAtomic`) matches type names it derives from.
fn untyped_attribute_matches(type_name: &QName) -> bool {
    is_xs(type_name, &["untypedAtomic", "anyAtomicType", "anySimpleType", "anyType"])
}

/// An item type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemType {
    /// `item()`
    AnyItem,
    /// An atomic type such as `xs:integer`.
    Atomic(AtomicType),
    /// The union type `xs:numeric`.
    Numeric,
    /// A kind test.
    Kind(KindTest),
    /// A type with an empty value space, such as `xs:error` or the
    /// abstract `xs:NOTATION` (Pegnix never creates NOTATION values).
    NoValue(QName),
}

impl ItemType {
    /// Whether `item` is an instance of this item type.
    pub fn matches(&self, item: &Item) -> bool {
        match (self, item) {
            (ItemType::AnyItem, _) => true,
            (ItemType::Atomic(t), Item::Atomic(a)) => a.atomic_type().derives_from(*t),
            (ItemType::Numeric, Item::Atomic(a)) => a.is_numeric(),
            (ItemType::Kind(k), Item::Node(n)) => k.matches(n),
            (ItemType::NoValue(_), _) => false,
            _ => false,
        }
    }
}

/// A sequence type: `empty-sequence()` or an item type with an occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SequenceType {
    /// The item type; `None` means `empty-sequence()`.
    pub item: Option<ItemType>,
    /// The occurrence indicator.
    pub occurrence: Occurrence,
}

impl SequenceType {
    /// `empty-sequence()`
    pub const EMPTY: SequenceType = SequenceType { item: None, occurrence: Occurrence::Optional };

    /// An item type with an occurrence indicator.
    pub fn new(item: ItemType, occurrence: Occurrence) -> Self {
        Self { item: Some(item), occurrence }
    }

    /// `item()*`
    pub fn any() -> Self {
        Self::new(ItemType::AnyItem, Occurrence::ZeroOrMore)
    }

    /// An atomic type with an occurrence.
    pub fn atomic(t: AtomicType, occurrence: Occurrence) -> Self {
        Self::new(ItemType::Atomic(t), occurrence)
    }

    /// Whether `sequence` matches this sequence type (§2.5.5).
    pub fn matches(&self, sequence: &Sequence) -> bool {
        match &self.item {
            None => sequence.is_empty(),
            Some(t) => self.occurrence.allows(sequence.len()) && sequence.iter().all(|i| t.matches(i)),
        }
    }
}

impl fmt::Display for KindTest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn name_test(f: &mut fmt::Formatter<'_>, kw: &str, t: &NodeNameTest) -> fmt::Result {
            write!(f, "{kw}(")?;
            match (&t.name, &t.type_name) {
                (None, None) => {}
                (name, ty) => {
                    match name {
                        Some(n) => write!(f, "{n}")?,
                        None => f.write_str("*")?,
                    }
                    if let Some(ty) = ty {
                        write!(f, ", {ty}{}", if t.nillable { "?" } else { "" })?;
                    }
                }
            }
            f.write_str(")")
        }
        match self {
            KindTest::AnyNode => f.write_str("node()"),
            KindTest::Text => f.write_str("text()"),
            KindTest::Comment => f.write_str("comment()"),
            KindTest::NamespaceNode => f.write_str("namespace-node()"),
            KindTest::ProcessingInstruction(None) => f.write_str("processing-instruction()"),
            KindTest::ProcessingInstruction(Some(t)) => write!(f, "processing-instruction({t})"),
            KindTest::Document(None) => f.write_str("document-node()"),
            KindTest::Document(Some(inner)) => write!(f, "document-node({inner})"),
            KindTest::Element(t) => name_test(f, "element", t),
            KindTest::Attribute(t) => name_test(f, "attribute", t),
        }
    }
}

impl fmt::Display for ItemType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ItemType::AnyItem => f.write_str("item()"),
            ItemType::Atomic(t) => write!(f, "xs:{}", t.local_name()),
            ItemType::Numeric => f.write_str("xs:numeric"),
            ItemType::Kind(k) => write!(f, "{k}"),
            ItemType::NoValue(name) => write!(f, "{name}"),
        }
    }
}

impl fmt::Display for SequenceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.item {
            None => f.write_str("empty-sequence()"),
            Some(t) => write!(f, "{t}{}", self.occurrence.suffix()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic::AtomicValue;

    #[test]
    fn atomic_matching() {
        let t = SequenceType::atomic(AtomicType::Decimal, Occurrence::OneOrMore);
        assert!(t.matches(&Sequence::from(1)));
        assert!(!t.matches(&Sequence::empty()));
        assert!(!t.matches(&Sequence::from(1.0)));
        assert!(SequenceType::EMPTY.matches(&Sequence::empty()));
        assert!(ItemType::Numeric.matches(&Item::from(AtomicValue::Float(1.0))));
        assert_eq!(t.to_string(), "xs:decimal+");
    }
}
