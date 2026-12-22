//! Sequence types (XPath 3.1 §2.5.4) and their matching rules (§2.5.5).
//!
//! Type names in `element()` and `attribute()` tests are compared with the
//! annotations of the nodes: `xs:untyped` and `xs:untypedAtomic` unless the
//! document was validated against a schema.

use std::fmt;
use std::sync::Arc;

use crate::atomic::AtomicType;
use crate::budget::WorkBudget;
use crate::error::Result;
use crate::item::Item;
use crate::namespaces;
use crate::node::{Node, NodeKind};
use crate::qname::QName;
use crate::schema::{AttributeDeclaration, ElementDeclaration, SchemaType, Variety};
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
    /// The type, if it is user-defined. The members of a union match as well.
    pub ty: Option<Arc<SchemaType>>,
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
    /// `schema-element(N)`
    SchemaElement(Arc<ElementDeclaration>),
    /// `schema-attribute(N)`
    SchemaAttribute(Arc<AttributeDeclaration>),
}

impl PartialEq for ElementDeclaration {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for ElementDeclaration {}

impl PartialEq for AttributeDeclaration {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for AttributeDeclaration {}

impl PartialEq for SchemaType {
    fn eq(&self, other: &Self) -> bool {
        self.is_same(other)
    }
}

impl Eq for SchemaType {}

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
                    && test
                        .type_name
                        .as_ref()
                        .is_none_or(|t| annotation_matches(node, t, test) && (test.nillable || !node.is_nilled()))
            }
            KindTest::Attribute(test) => {
                node.kind() == NodeKind::Attribute
                    && name_matches(test, node)
                    && test.type_name.as_ref().is_none_or(|t| annotation_matches(node, t, test))
            }
            KindTest::SchemaElement(declaration) => {
                // The type is that of the declaration with the name of the
                // node (XPath 3.1 §2.5.5.4).
                node.kind() == NodeKind::Element
                    && declaration.members.iter().find(|m| node.name() == Some(&m.name)).is_some_and(|member| {
                        node.type_annotation().is_some_and(|t| t.derives_from(&member.ty))
                            && (member.nillable || !node.is_nilled())
                    })
            }
            KindTest::SchemaAttribute(declaration) => {
                node.kind() == NodeKind::Attribute
                    && node.name() == Some(&declaration.name)
                    && node.type_annotation().is_some_and(|t| t.derives_from(&declaration.ty))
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

fn annotation_matches(node: &Node, type_name: &QName, test: &NodeNameTest) -> bool {
    node.type_annotation().is_some_and(|t| match &test.ty {
        Some(ty) => t.derives_from(ty),
        None => t.derives_from_name(type_name),
    })
}

fn builtin_subtype(a: &QName, b: &QName) -> bool {
    a.namespace() == Some(namespaces::XS) && SchemaType::builtin(a.local_name()).is_some_and(|t| t.derives_from_name(b))
}

/// Subtyping of atomic and pure union types: a union is a subtype if every
/// member is.
fn schema_subtype(a: &SchemaType, b: &SchemaType) -> bool {
    a.derives_from(b)
        || matches!(&a.variety, Variety::Union(members) if !a.restricted_union
            && members.iter().all(|m| schema_subtype(m, b)))
}

/// An item type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemType {
    /// `item()`
    AnyItem,
    /// An atomic type such as `xs:integer`.
    Atomic(AtomicType),
    /// A user-defined atomic type or pure union type.
    Schema(Arc<SchemaType>),
    /// The union type `xs:numeric`.
    Numeric,
    /// A kind test.
    Kind(KindTest),
    /// A type with an empty value space, such as `xs:error` or the
    /// `xs:NOTATION`, which only has values of derived types.
    NoValue(QName),
    /// `function(*)`: any function item, map or array.
    AnyFunction,
    /// `function(P1, ...) as R`.
    TypedFunction(Box<FunctionTest>),
    /// `map(*)`.
    AnyMap,
    /// `map(K, V)`.
    TypedMap(Box<(ItemType, SequenceType)>),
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
        (Schema(x), Schema(y)) => schema_subtype(x, y),
        (Schema(x), Atomic(y)) => schema_subtype(x, &SchemaType::of_atomic(*y)),
        (Atomic(x), Schema(y)) => schema_subtype(&SchemaType::of_atomic(*x), y),
        (Schema(x), Numeric) => [AtomicType::Decimal, AtomicType::Float, AtomicType::Double]
            .iter()
            .any(|t| schema_subtype(x, &SchemaType::of_atomic(*t))),
        (Numeric, Atomic(AtomicType::AnyAtomic)) => true,
        (Kind(_), Kind(KindTest::AnyNode)) => true,
        (Kind(KindTest::Element(x)), Kind(KindTest::Element(y)))
        | (Kind(KindTest::Attribute(x)), Kind(KindTest::Attribute(y))) => {
            (y.name.is_none() || x.name == y.name)
                && (x.nillable <= y.nillable || y.type_name.is_none())
                && match (&x.type_name, &y.type_name) {
                    (_, None) => true,
                    (Some(a), Some(b)) => {
                        a == b
                            || match (&x.ty, &y.ty) {
                                (Some(x), Some(y)) => x.derives_from(y),
                                (Some(x), None) => x.derives_from_name(b),
                                (None, Some(y)) => {
                                    let builtin = SchemaType::builtin(a.local_name());
                                    is_xs(a, &[a.local_name()]) && builtin.is_some_and(|t| t.derives_from(y))
                                }
                                (None, None) => builtin_subtype(a, b),
                            }
                    }
                    (None, Some(b)) => is_xs(b, &["anyType"]) && y.nillable,
                }
        }
        (Kind(KindTest::SchemaElement(x)), Kind(KindTest::SchemaElement(y))) => {
            x.members.iter().all(|m| y.members.iter().any(|n| n.name == m.name)) && x.ty.derives_from(&y.ty)
        }
        (Kind(KindTest::SchemaElement(x)), Kind(KindTest::Element(y))) => {
            y.name.as_ref().is_none_or(|n| x.members.iter().all(|m| m.name == *n))
                && y.type_name.as_ref().is_none_or(|t| x.ty.derives_from_name(t) && (y.nillable || !x.nillable))
        }
        (Kind(KindTest::SchemaAttribute(x)), Kind(KindTest::Attribute(y))) => {
            y.name.as_ref().is_none_or(|n| *n == x.name)
                && y.type_name.as_ref().is_none_or(|t| x.ty.derives_from_name(t))
        }
        (Kind(KindTest::Document(Some(x))), Kind(KindTest::Document(Some(y)))) => {
            item_subtype(&Kind((**x).clone()), &Kind((**y).clone()))
        }
        (Kind(KindTest::Document(_)), Kind(KindTest::Document(None))) => true,
        (TypedFunction(_) | AnyMap | TypedMap(_) | AnyArray | TypedArray(_), AnyFunction) => true,
        (TypedFunction(x), TypedFunction(y)) => {
            x.params.len() == y.params.len()
                && y.params.iter().zip(&x.params).all(|(p, q)| is_subtype(p, q))
                && is_subtype(&x.result, &y.result)
        }
        (TypedMap(_), AnyMap) | (TypedArray(_), AnyArray) => true,
        (TypedMap(x), TypedMap(y)) => item_subtype(&x.0, &y.0) && is_subtype(&x.1, &y.1),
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
    /// The number of the test for this type, see [`Sequence::all_pass`]. Types with names have none.
    pub fn number(&self) -> u32 {
        // Those below are for conversions.
        const FIRST: u32 = 1 << 16;
        let is_plain = |test: &NodeNameTest| test.name.is_none() && test.type_name.is_none() && test.ty.is_none();
        FIRST
            + match self {
                ItemType::Atomic(t) => 1000 + *t as u32,
                ItemType::Numeric => 0,
                ItemType::AnyFunction => 1,
                ItemType::AnyMap => 2,
                ItemType::AnyArray => 3,
                ItemType::Kind(KindTest::AnyNode) => 4,
                ItemType::Kind(KindTest::Element(test)) if is_plain(test) => 5,
                ItemType::Kind(KindTest::Attribute(test)) if is_plain(test) => 6,
                ItemType::Kind(KindTest::Text) => 7,
                ItemType::Kind(KindTest::Comment) => 8,
                ItemType::Kind(KindTest::ProcessingInstruction(None)) => 9,
                ItemType::Kind(KindTest::NamespaceNode) => 10,
                ItemType::Kind(KindTest::Document(None)) => 11,
                _ => return 0,
            }
    }

    /// Whether an atomic value is an instance of this item type.
    pub fn matches_atomic(&self, a: &crate::AtomicValue) -> bool {
        match self {
            ItemType::AnyItem => true,
            ItemType::Atomic(t) => a.atomic_type().derives_from(*t),
            ItemType::Schema(t) => a.schema_type().derives_from(t),
            ItemType::Numeric => a.is_numeric(),
            _ => false,
        }
    }

    /// Whether `item` is an instance of this item type.
    pub fn matches(&self, item: &Item) -> bool {
        match (self, item) {
            (ItemType::AnyItem, _) => true,
            (t, Item::Atomic(a)) => t.matches_atomic(a),
            (ItemType::Kind(k), Item::Node(n)) => k.matches(n),
            (ItemType::NoValue(_), _) => false,
            (ItemType::AnyFunction, i) => i.is_function(),
            (ItemType::AnyMap, Item::Map(_)) | (ItemType::AnyArray, Item::Array(_)) => true,
            (ItemType::TypedMap(t), Item::Map(m)) => m.entries().all(|(k, v)| t.0.matches_atomic(k) && t.1.matches(v)),
            (ItemType::TypedArray(t), Item::Array(a)) => a.members().iter().all(|m| t.matches(m)),
            // The number comes first: `concat` can have billions of parameters.
            (ItemType::TypedFunction(test), Item::Function(f)) if f.arity() != test.params.len() => false,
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

    /// Exactly one item of a type.
    pub fn one(item: ItemType) -> Self {
        Self::new(item, Occurrence::One)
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
            // Long sequences are passed on and on as `item()*`.
            Some(ItemType::AnyItem) => self.occurrence.allows(sequence.len()),
            Some(t) => self.occurrence.allows(sequence.len()) && sequence.all_pass(t.number(), &mut |i| t.matches(i)),
        }
    }

    /// Like [`SequenceType::matches`], but takes its steps from `budget`.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it was cancelled.
    pub fn matches_within(&self, sequence: &Sequence, budget: &WorkBudget) -> Result<bool> {
        self.spend_matching(sequence, budget)?;
        Ok(self.matches(sequence))
    }

    fn spend_matching(&self, sequence: &Sequence, budget: &WorkBudget) -> Result<()> {
        let members = match &self.item {
            None => return Ok(()),
            Some(_) if !self.occurrence.allows(sequence.len()) => return Ok(()),
            // Only the number of items matters.
            Some(ItemType::AnyItem) => return Ok(()),
            Some(ItemType::TypedMap(t)) => &t.1,
            Some(ItemType::TypedArray(t)) => t,
            Some(ItemType::TypedFunction(t)) => &t.result,
            Some(_) => return budget.spend_items(sequence.len()),
        };
        // Every value in maps and arrays is looked at. The recursion is as
        // deep as the type is nested.
        for item in sequence.iter() {
            budget.spend(1)?;
            match item {
                Item::Map(m) => {
                    for (_, v) in m.entries() {
                        budget.spend(1)?;
                        members.spend_matching(v, budget)?;
                    }
                }
                Item::Array(a) => {
                    for v in a.members() {
                        budget.spend(1)?;
                        members.spend_matching(v, budget)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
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
            KindTest::SchemaElement(d) => write!(f, "{d:?}"),
            KindTest::SchemaAttribute(d) => write!(f, "{d:?}"),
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
            ItemType::Schema(t) => f.write_str(&t.describe()),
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
            ItemType::TypedMap(m) => write!(f, "map({}, {})", m.0, m.1),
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
