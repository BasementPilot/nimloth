//! Static types (XPath 3.1 §2.5.4 with the static typing rules approximated).
//!
//! A [`StaticType`] is an item kind plus a cardinality range. Inference is
//! sound but approximate: the inferred type always includes every value the
//! expression can produce, so it can be used to prove that something can
//! *never* happen (a predicate can never be numeric, an operation can never
//! succeed), never the reverse.

use std::fmt;

use nimloth_xdm::atomic::cast_from_str;
use nimloth_xdm::schema::Variety;
use nimloth_xdm::types::{ItemType, KindTest, NodeNameTest, Occurrence, SequenceType};
use nimloth_xdm::{AtomicType, AtomicValue, Item, NodeKind, QName, Sequence};

/// The maximum number of items.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Max {
    Zero,
    One,
    Many,
}

/// The kind of every item of a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ItemKind {
    /// Any item (unknown).
    Any,
    /// Any node.
    AnyNode,
    /// Nodes of one kind.
    Node(NodeKind),
    /// Any atomic value.
    AnyAtomic,
    /// Some numeric type.
    Numeric,
    /// Atomic values of this type or a subtype.
    Atomic(AtomicType),
    /// Function items, maps or arrays.
    Function,
    /// No items at all (the empty sequence).
    Nothing,
}

/// A static type: item kind and cardinality range `[min_one ? 1 : 0, max]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StaticType {
    pub item: ItemKind,
    pub min_one: bool,
    pub max: Max,
}

impl StaticType {
    pub fn any() -> Self {
        StaticType { item: ItemKind::Any, min_one: false, max: Max::Many }
    }

    pub fn empty() -> Self {
        StaticType { item: ItemKind::Nothing, min_one: false, max: Max::Zero }
    }

    pub fn one(item: ItemKind) -> Self {
        StaticType { item, min_one: true, max: Max::One }
    }

    pub fn optional(item: ItemKind) -> Self {
        StaticType { item, min_one: false, max: Max::One }
    }

    pub fn many(item: ItemKind) -> Self {
        StaticType { item, min_one: false, max: Max::Many }
    }

    pub fn atomic(t: AtomicType) -> Self {
        StaticType::one(ItemKind::Atomic(t))
    }

    pub fn boolean() -> Self {
        StaticType::atomic(AtomicType::Boolean)
    }

    /// The type of the exact value `seq`.
    pub fn of_value(seq: &Sequence) -> Self {
        let mut ty = StaticType::empty();
        for item in seq.iter() {
            let kind = match item {
                Item::Atomic(a) => ItemKind::Atomic(a.atomic_type()),
                Item::Node(n) => ItemKind::Node(n.kind()),
                Item::Function(_) | Item::Map(_) | Item::Array(_) => ItemKind::Function,
            };
            ty = ty.concat(&StaticType::one(kind));
        }
        ty
    }

    /// The type of a declared sequence type.
    pub fn of_sequence_type(st: &SequenceType) -> Self {
        let Some(item) = &st.item else {
            return StaticType::empty();
        };
        let kind = match item {
            ItemType::AnyItem => ItemKind::Any,
            ItemType::Atomic(AtomicType::AnyAtomic) => ItemKind::AnyAtomic,
            ItemType::Atomic(t) => ItemKind::Atomic(*t),
            ItemType::Schema(t) => match &t.variety {
                Variety::Atomic(t) => ItemKind::Atomic(*t),
                _ => ItemKind::AnyAtomic,
            },
            ItemType::Numeric => ItemKind::Numeric,
            ItemType::NoValue(_) => return StaticType::empty(),
            ItemType::AnyFunction
            | ItemType::TypedFunction(_)
            | ItemType::AnyMap
            | ItemType::TypedMap(_)
            | ItemType::AnyArray
            | ItemType::TypedArray(_) => ItemKind::Function,
            ItemType::Kind(k) => match k {
                KindTest::AnyNode => ItemKind::AnyNode,
                KindTest::Document(_) => ItemKind::Node(NodeKind::Document),
                KindTest::Element(_) | KindTest::SchemaElement(_) => ItemKind::Node(NodeKind::Element),
                KindTest::Attribute(_) | KindTest::SchemaAttribute(_) => ItemKind::Node(NodeKind::Attribute),
                KindTest::Text => ItemKind::Node(NodeKind::Text),
                KindTest::Comment => ItemKind::Node(NodeKind::Comment),
                KindTest::ProcessingInstruction(_) => ItemKind::Node(NodeKind::ProcessingInstruction),
                KindTest::NamespaceNode => ItemKind::Node(NodeKind::Namespace),
            },
        };
        let (min_one, max) = match st.occurrence {
            Occurrence::One => (true, Max::One),
            Occurrence::Optional => (false, Max::One),
            Occurrence::ZeroOrMore => (false, Max::Many),
            Occurrence::OneOrMore => (true, Max::Many),
        };
        StaticType { item: kind, min_one, max }
    }

    /// The type as it is written in expressions.
    pub fn to_sequence_type(&self) -> SequenceType {
        let any_name = || NodeNameTest { name: None, type_name: None, nillable: false, ty: None };
        let node = |kind| match kind {
            NodeKind::Document => KindTest::Document(None),
            NodeKind::Element => KindTest::Element(any_name()),
            NodeKind::Attribute => KindTest::Attribute(any_name()),
            NodeKind::Text => KindTest::Text,
            NodeKind::Comment => KindTest::Comment,
            NodeKind::ProcessingInstruction => KindTest::ProcessingInstruction(None),
            NodeKind::Namespace => KindTest::NamespaceNode,
        };
        let occurrence = match (self.min_one, self.max) {
            (_, Max::Zero) => return SequenceType::EMPTY,
            (true, Max::One) => Occurrence::One,
            (false, Max::One) => Occurrence::Optional,
            (true, Max::Many) => Occurrence::OneOrMore,
            (false, Max::Many) => Occurrence::ZeroOrMore,
        };
        let item = match &self.item {
            ItemKind::Nothing => return SequenceType::EMPTY,
            ItemKind::Any => ItemType::AnyItem,
            ItemKind::AnyNode => ItemType::Kind(KindTest::AnyNode),
            ItemKind::Node(kind) => ItemType::Kind(node(*kind)),
            ItemKind::AnyAtomic => ItemType::Atomic(AtomicType::AnyAtomic),
            ItemKind::Numeric => ItemType::Numeric,
            ItemKind::Atomic(atomic) => ItemType::Atomic(*atomic),
            ItemKind::Function => ItemType::AnyFunction,
        };
        SequenceType { item: Some(item), occurrence }
    }

    /// The type of `(a, b)`.
    pub fn concat(&self, other: &StaticType) -> StaticType {
        let max = match (self.max, other.max) {
            (Max::Zero, m) | (m, Max::Zero) => m,
            _ => Max::Many,
        };
        StaticType { item: join(&self.item, &other.item), min_one: self.min_one || other.min_one, max }
    }

    /// The type of a value that is either `a` or `b`.
    pub fn union(&self, other: &StaticType) -> StaticType {
        StaticType {
            item: join(&self.item, &other.item),
            min_one: self.min_one && other.min_one,
            max: self.max.max(other.max),
        }
    }

    /// The type of `for $x in a return b`-like iteration: items of `body`,
    /// cardinality multiplied.
    pub fn repeat(&self, body: &StaticType) -> StaticType {
        let max = match (self.max, body.max) {
            (Max::Zero, _) | (_, Max::Zero) => Max::Zero,
            (Max::One, Max::One) => Max::One,
            _ => Max::Many,
        };
        let item = if max == Max::Zero { ItemKind::Nothing } else { body.item.clone() };
        StaticType { item, min_one: self.min_one && body.min_one, max }
    }

    /// The same item kind, possibly empty.
    pub fn or_empty(&self) -> StaticType {
        StaticType { min_one: false, ..self.clone() }
    }

    /// Whether no item can be numeric (so the value can never be used as a
    /// positional predicate).
    pub fn never_numeric(&self) -> bool {
        match &self.item {
            ItemKind::AnyNode | ItemKind::Node(_) | ItemKind::Nothing | ItemKind::Function => true,
            ItemKind::Atomic(t) => !t.is_numeric() && *t != AtomicType::AnyAtomic,
            ItemKind::Any | ItemKind::AnyAtomic | ItemKind::Numeric => false,
        }
    }

    /// The type after atomization. Elements and attributes of validated
    /// documents and arrays atomize to any number of values of any type.
    pub fn atomized(&self) -> StaticType {
        let item = match &self.item {
            ItemKind::Node(NodeKind::Element | NodeKind::Attribute)
            | ItemKind::AnyNode
            | ItemKind::Any
            | ItemKind::Function => {
                return if self.max == Max::Zero { self.clone() } else { StaticType::many(ItemKind::AnyAtomic) };
            }
            ItemKind::Node(NodeKind::Comment | NodeKind::ProcessingInstruction | NodeKind::Namespace) => {
                ItemKind::Atomic(AtomicType::String)
            }
            ItemKind::Node(_) => ItemKind::Atomic(AtomicType::UntypedAtomic),
            other => other.clone(),
        };
        StaticType { item, ..self.clone() }
    }
}

/// Whether a value with the static type `t` can be one of `required`: an `xs:decimal` may be an `xs:integer`.
pub(crate) fn may_be(t: AtomicType, required: AtomicType) -> bool {
    t.derives_from(required) || required.derives_from(t)
}

/// The least item kind containing both.
pub(crate) fn join(a: &ItemKind, b: &ItemKind) -> ItemKind {
    use ItemKind::*;
    match (a, b) {
        (Nothing, x) | (x, Nothing) => x.clone(),
        (x, y) if x == y => x.clone(),
        (Node(_) | AnyNode, Node(_) | AnyNode) => AnyNode,
        (Atomic(x), Atomic(y)) => {
            if x.is_numeric() && y.is_numeric() {
                let mut t = *x;
                while !y.derives_from(t) {
                    match t.parent() {
                        Some(p) => t = p,
                        None => return AnyAtomic,
                    }
                }
                if t == AtomicType::AnyAtomic { Numeric } else { Atomic(t) }
            } else {
                let mut t = *x;
                while !y.derives_from(t) {
                    match t.parent() {
                        Some(p) => t = p,
                        None => return AnyAtomic,
                    }
                }
                if t == AtomicType::AnyAtomic { AnyAtomic } else { Atomic(t) }
            }
        }
        (Numeric, Atomic(t)) | (Atomic(t), Numeric) if t.is_numeric() => Numeric,
        (Numeric | Atomic(_) | AnyAtomic, Numeric | Atomic(_) | AnyAtomic) => AnyAtomic,
        _ => Any,
    }
}

/// The atomic type of a value, if a sample of it is representative of
/// every value the expression can produce. `ItemKind::Atomic(t)` admits
/// subtypes of `t`; that is harmless for operators except for
/// `xs:duration`, whose subtypes support operations `xs:duration` does not.
/// Where a certain type is required, look at [`may_be`] as well.
pub(crate) fn concrete_atomic(ty: &StaticType) -> Option<AtomicType> {
    match &ty.item {
        ItemKind::Atomic(t)
            if !matches!(t, AtomicType::AnyAtomic | AtomicType::UntypedAtomic | AtomicType::Duration) =>
        {
            Some(*t)
        }
        _ => None,
    }
}

/// A valid value of type `t`, used to check statically whether an
/// operation on values of that type can ever succeed.
pub(crate) fn sample(t: AtomicType) -> Option<AtomicValue> {
    use AtomicType as T;
    let lexical = match t {
        T::QName => return Some(AtomicValue::QName(QName::local("a"))),
        T::String
        | T::NormalizedString
        | T::Token
        | T::NmToken
        | T::Name
        | T::NcName
        | T::Id
        | T::IdRef
        | T::Entity => "a",
        T::Language => "en",
        T::AnyUri => "http://example.org/",
        T::Boolean => "true",
        T::NonPositiveInteger => "0",
        T::NegativeInteger => "-1",
        t if t.is_integer() => "1",
        T::Decimal | T::Float | T::Double => "1.5",
        T::DateTime | T::DateTimeStamp => "2000-01-01T00:00:00Z",
        T::Date => "2000-01-01",
        T::Time => "00:00:00",
        T::GYearMonth => "2000-01",
        T::GYear => "2000",
        T::GMonthDay => "--01-01",
        T::GDay => "---01",
        T::GMonth => "--01",
        T::Duration | T::DayTimeDuration => "P1D",
        T::YearMonthDuration => "P1M",
        T::HexBinary => "00",
        T::Base64Binary => "AA==",
        _ => return None,
    };
    cast_from_str(lexical, t).ok()
}

/// A one-item sequence holding a sample of `t`.
pub(crate) fn sample_sequence(t: AtomicType) -> Option<Sequence> {
    sample(t).map(Sequence::from)
}

impl fmt::Display for StaticType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let item = match &self.item {
            ItemKind::Nothing => return f.write_str("empty-sequence()"),
            ItemKind::Any => "item()".to_owned(),
            ItemKind::AnyNode => "node()".to_owned(),
            ItemKind::Node(NodeKind::Document) => "document-node()".to_owned(),
            ItemKind::Node(NodeKind::Namespace) => "namespace-node()".to_owned(),
            ItemKind::Node(k) => format!("{}()", k.name()),
            ItemKind::AnyAtomic => "xs:anyAtomicType".to_owned(),
            ItemKind::Function => "function(*)".to_owned(),
            ItemKind::Numeric => "xs:numeric".to_owned(),
            ItemKind::Atomic(t) => format!("xs:{}", t.local_name()),
        };
        let occurrence = match (self.min_one, self.max) {
            (true, Max::One) => "",
            (false, Max::One) => "?",
            (true, Max::Many) => "+",
            (false, Max::Many) => "*",
            (_, Max::Zero) => "",
        };
        write!(f, "{item}{occurrence}")
    }
}
