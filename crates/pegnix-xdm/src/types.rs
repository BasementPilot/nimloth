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
    /// `function(*)`: any function item, map or array.
    AnyFunction,
    /// `function(P1, ...) as R`.
    TypedFunction(Box<FunctionTest>),
    /// `map(*)`.
    AnyMap,
    /// `map(K, V)`.
    TypedMap(Box<(AtomicType, SequenceType)>),
    /// `array(*)`.
    AnyArray,
    /// `array(T)`.
    TypedArray(Box<SequenceType>),
}

/// The signature in a typed function test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionTest {
    /// Parameter types.
    pub params: Vec<SequenceType>,
    /// Result type.
    pub result: SequenceType,
}

fn occurrence_range(o: Occurrence) -> (usize, usize) {
    match o {
        Occurrence::One => (1, 1),
        Occurrence::Optional => (0, 1),
        Occurrence::ZeroOrMore => (0, usize::MAX),
        Occurrence::OneOrMore => (1, usize::MAX),
    }
}

/// Whether every value of sequence type `a` is a value of `b` (XPath 3.1
/// §2.5.6.1, without schema types).
pub fn is_subtype(a: &SequenceType, b: &SequenceType) -> bool {
    match (&a.item, &b.item) {
        (None, None) => true,
        (None, Some(_)) => occurrence_range(b.occurrence).0 == 0,
        (Some(_), None) => false,
        (Some(x), Some(y)) => {
            let (amin, amax) = occurrence_range(a.occurrence);
            let (bmin, bmax) = occurrence_range(b.occurrence);
            amin >= bmin && amax <= bmax && item_subtype(x, y)
        }
    }
}

fn any_atomic(occurrence: Occurrence) -> SequenceType {
    SequenceType::new(ItemType::Atomic(AtomicType::AnyAtomic), occurrence)
}

fn with_empty(t: &SequenceType) -> SequenceType {
    let occurrence = match t.occurrence {
        Occurrence::One | Occurrence::Optional => Occurrence::Optional,
        _ => Occurrence::ZeroOrMore,
    };
    SequenceType { item: t.item.clone(), occurrence }
}

/// Whether every item of type `a` is an item of type `b` (§2.5.6.2).
pub fn item_subtype(a: &ItemType, b: &ItemType) -> bool {
    use ItemType::*;
    if a == b || matches!(b, AnyItem) || matches!(a, NoValue(_)) {
        return true;
    }
    match (a, b) {
        (Atomic(x), Atomic(y)) => x.derives_from(*y),
        (Atomic(x), Numeric) => x.is_numeric(),
        (Numeric, Atomic(AtomicType::AnyAtomic)) => true,
        (Kind(_), Kind(KindTest::AnyNode)) => true,
        (Kind(KindTest::Element(x)), Kind(KindTest::Element(y)))
        | (Kind(KindTest::Attribute(x)), Kind(KindTest::Attribute(y))) => {
            (y.name.is_none() || x.name == y.name) && (y.type_name.is_none() || x.type_name == y.type_name)
        }
        (Kind(KindTest::Document(_)), Kind(KindTest::Document(None))) => true,
        (TypedFunction(_) | AnyMap | TypedMap(_) | AnyArray | TypedArray(_), AnyFunction) => true,
        (TypedFunction(x), TypedFunction(y)) => {
            x.params.len() == y.params.len()
                && y.params.iter().zip(&x.params).all(|(p, q)| is_subtype(p, q))
                && is_subtype(&x.result, &y.result)
        }
        (TypedMap(_), AnyMap) | (TypedArray(_), AnyArray) => true,
        (TypedMap(x), TypedMap(y)) => x.0.derives_from(y.0) && is_subtype(&x.1, &y.1),
        (TypedArray(x), TypedArray(y)) => is_subtype(x, y),
        // map(K, V) is a function(xs:anyAtomicType) as V?
        (AnyMap, TypedFunction(f)) => {
            f.params.len() == 1
                && is_subtype(&f.params[0], &any_atomic(Occurrence::One))
                && is_subtype(&SequenceType::any(), &f.result)
        }
        (TypedMap(m), TypedFunction(f)) => {
            f.params.len() == 1
                && is_subtype(&f.params[0], &any_atomic(Occurrence::One))
                && is_subtype(&with_empty(&m.1), &f.result)
        }
        // array(T) is a function(xs:integer) as T
        (AnyArray, TypedFunction(f)) => {
            f.params.len() == 1
                && is_subtype(&f.params[0], &SequenceType::atomic(AtomicType::Integer, Occurrence::One))
                && is_subtype(&SequenceType::any(), &f.result)
        }
        (TypedArray(t), TypedFunction(f)) => {
            f.params.len() == 1
                && is_subtype(&f.params[0], &SequenceType::atomic(AtomicType::Integer, Occurrence::One))
                && is_subtype(t, &f.result)
        }
        _ => false,
    }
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
            (ItemType::AnyFunction, i) => i.is_function(),
            (ItemType::AnyMap, Item::Map(_)) | (ItemType::AnyArray, Item::Array(_)) => true,
            (ItemType::TypedMap(t), Item::Map(m)) => {
                m.entries().all(|(k, v)| k.atomic_type().derives_from(t.0) && t.1.matches(v))
            }
            (ItemType::TypedArray(t), Item::Array(a)) => a.members().iter().all(|m| t.matches(m)),
            (ItemType::TypedFunction(test), Item::Function(f)) => {
                let signature = FunctionTest { params: f.parameter_types(), result: f.return_type() };
                item_subtype(&ItemType::TypedFunction(Box::new(signature)), &ItemType::TypedFunction(test.clone()))
            }
            // A map matches a function test if its keys and values conform
            // to the implied signature function(xs:anyAtomicType) as V?.
            (ItemType::TypedFunction(test), Item::Map(m)) => {
                test.params.len() == 1
                    && is_subtype(&test.params[0], &any_atomic(Occurrence::One))
                    && test.result.matches(&Sequence::empty())
                    && m.entries().all(|(_, v)| test.result.matches(v))
            }
            (ItemType::TypedFunction(test), Item::Array(a)) => {
                test.params.len() == 1
                    && is_subtype(&test.params[0], &SequenceType::atomic(AtomicType::Integer, Occurrence::One))
                    && a.members().iter().all(|m| test.result.matches(m))
            }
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
            ItemType::AnyFunction => f.write_str("function(*)"),
            ItemType::TypedFunction(t) => {
                f.write_str("function(")?;
                for (i, p) in t.params.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{p}")?;
                }
                write!(f, ") as {}", t.result)
            }
            ItemType::AnyMap => f.write_str("map(*)"),
            ItemType::TypedMap(m) => write!(f, "map(xs:{}, {})", m.0.local_name(), m.1),
            ItemType::AnyArray => f.write_str("array(*)"),
            ItemType::TypedArray(t) => write!(f, "array({t})"),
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
