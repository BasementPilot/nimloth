//! U-types: sets of the 28 fundamental item types (§19.1).

use std::ops::{BitAnd, BitOr};
use std::rc::Rc;

use nimloth_xdm::node::Axis;
use nimloth_xdm::schema::Variety;
use nimloth_xdm::types::{ItemType, KindTest, SequenceType};
use nimloth_xdm::{AtomicType, NodeKind, SchemaType};
use nimloth_xpath::ast::{CastTarget, NodeTest};

/// A set of fundamental item types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Kinds(u32);

impl BitOr for Kinds {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitAnd for Kinds {
    type Output = Self;

    fn bitand(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

/// The primitive types, in the order of their bits.
const PRIMITIVE: [AtomicType; 20] = [
    AtomicType::Boolean,
    AtomicType::Double,
    AtomicType::Decimal,
    AtomicType::Float,
    AtomicType::String,
    AtomicType::DateTime,
    AtomicType::Date,
    AtomicType::Time,
    AtomicType::GYear,
    AtomicType::GYearMonth,
    AtomicType::GMonth,
    AtomicType::GMonthDay,
    AtomicType::GDay,
    AtomicType::AnyUri,
    AtomicType::QName,
    AtomicType::Notation,
    AtomicType::Base64Binary,
    AtomicType::HexBinary,
    AtomicType::Duration,
    AtomicType::UntypedAtomic,
];

impl Kinds {
    pub const NONE: Self = Self(0);
    pub const DOCUMENT: Self = Self(1);
    pub const ELEMENT: Self = Self(1 << 1);
    pub const ATTRIBUTE: Self = Self(1 << 2);
    const TEXT: Self = Self(1 << 3);
    const COMMENT: Self = Self(1 << 4);
    const INSTRUCTION: Self = Self(1 << 5);
    const NAMESPACE: Self = Self(1 << 6);
    pub const NODES: Self = Self(0x7f);
    /// Nodes with children.
    pub const PARENTS: Self = Self(0b11);
    /// What elements and documents have as children.
    const CHILDREN: Self = Self(0b11_1010);
    pub const ATOMIC: Self = Self(0xf_ffff << 7);
    pub const BOOLEAN: Self = Self(1 << 7);
    pub const DOUBLE: Self = Self(1 << 8);
    pub const DECIMAL: Self = Self(1 << 9);
    pub const NUMERIC: Self = Self(0b1110 << 7);
    pub const STRING: Self = Self(1 << 11);
    pub const FUNCTION: Self = Self(1 << 27);
    pub const ANY: Self = Self((1 << 28) - 1);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn meets(self, other: Self) -> bool {
        !(self & other).is_empty()
    }

    pub fn is_within(self, other: Self) -> bool {
        self & other == self
    }

    fn of_atomic(ty: AtomicType) -> Self {
        if ty == AtomicType::AnyAtomic {
            return Self::ATOMIC;
        }
        let primitive = ty.primitive();
        PRIMITIVE.iter().position(|p| *p == primitive).map_or(Self::ATOMIC, |i| Self(1 << (7 + i)))
    }

    fn of_schema(ty: &SchemaType) -> Self {
        match &ty.variety {
            Variety::Atomic(ty) => Self::of_atomic(*ty),
            Variety::Union(members) => members.iter().fold(Self::NONE, |all, m| all | Self::of_schema(m)),
            _ => Self::ATOMIC,
        }
    }

    fn of_test(test: &KindTest) -> Self {
        match test {
            KindTest::AnyNode => Self::NODES,
            KindTest::Document(_) => Self::DOCUMENT,
            KindTest::Element(_) | KindTest::SchemaElement(_) => Self::ELEMENT,
            KindTest::Attribute(_) | KindTest::SchemaAttribute(_) => Self::ATTRIBUTE,
            KindTest::Text => Self::TEXT,
            KindTest::Comment => Self::COMMENT,
            KindTest::ProcessingInstruction(_) => Self::INSTRUCTION,
            KindTest::NamespaceNode => Self::NAMESPACE,
        }
    }

    fn of_item(ty: &ItemType) -> Self {
        match ty {
            ItemType::AnyItem => Self::ANY,
            ItemType::Atomic(ty) => Self::of_atomic(*ty),
            ItemType::Schema(ty) => Self::of_schema(ty),
            ItemType::Numeric => Self::NUMERIC,
            ItemType::Kind(test) => Self::of_test(test),
            ItemType::NoValue(_) => Self::NONE,
            _ => Self::FUNCTION,
        }
    }

    pub fn of_cast(target: &CastTarget) -> Self {
        match target {
            CastTarget::Atomic(ty) => Self::of_atomic(*ty),
            CastTarget::Numeric => Self::NUMERIC,
            CastTarget::Error => Self::NONE,
            CastTarget::List(_) => Self::ATOMIC,
            CastTarget::Schema(ty) => Self::of_schema(ty),
        }
    }

    /// The nodes that an axis leads to from nodes of these kinds (§19.1.1).
    fn reached(self, axis: Axis) -> Self {
        let when = |condition: bool, kinds: Self| if condition { kinds } else { Self::NONE };
        match axis {
            Axis::SelfAxis => self,
            Axis::Attribute => when(self.meets(Self::ELEMENT), Self::ATTRIBUTE),
            Axis::Namespace => when(self.meets(Self::ELEMENT), Self::NAMESPACE),
            Axis::Child | Axis::Descendant => when(self.meets(Self::PARENTS), Self::CHILDREN),
            Axis::DescendantOrSelf => self.reached(Axis::Descendant) | self,
            Axis::FollowingSibling | Axis::PrecedingSibling | Axis::Following | Axis::Preceding => {
                when(self != Self::DOCUMENT, Self::CHILDREN)
            }
            Axis::Parent | Axis::Ancestor => when(self != Self::DOCUMENT, Self::PARENTS),
            Axis::AncestorOrSelf => self.reached(Axis::Ancestor) | self,
        }
    }

    /// The static type of a step from an item of these kinds (§19.1.1).
    pub fn step(self, axis: Axis, test: &NodeTest) -> Self {
        let context = self & Self::NODES;
        if context.is_empty() {
            return Self::NONE;
        }
        let wanted = match test {
            NodeTest::Kind(test) => Self::of_test(test),
            _ => match axis.principal_node_kind() {
                NodeKind::Attribute => Self::ATTRIBUTE,
                NodeKind::Namespace => Self::NAMESPACE,
                _ => Self::ELEMENT,
            },
        };
        context.reached(axis) & wanted
    }
}

/// A static type with what is known about functions, maps and arrays, which
/// §19.1 calls ancillary information.
#[derive(Clone, Debug)]
pub(super) struct Type {
    pub kinds: Kinds,
    pub item: Option<Rc<ItemType>>,
}

impl From<Kinds> for Type {
    fn from(kinds: Kinds) -> Self {
        Self { kinds, item: None }
    }
}

impl Type {
    /// The type of a declaration, which is `item()*` without one.
    pub fn declared(ty: Option<&SequenceType>) -> Self {
        match ty {
            None => Kinds::ANY.into(),
            Some(ty) => ty.item.as_ref().map_or_else(|| Kinds::NONE.into(), Self::of_item),
        }
    }

    pub fn of_item(item: &ItemType) -> Self {
        let kinds = Kinds::of_item(item);
        Self { kinds, item: (kinds == Kinds::FUNCTION).then(|| Rc::new(item.clone())) }
    }

    /// The values of a map or an array.
    pub fn value(&self) -> Self {
        match self.item.as_deref() {
            Some(ItemType::TypedMap(entry)) => Self::declared(Some(&entry.1)),
            Some(ItemType::TypedArray(member)) => Self::declared(Some(member)),
            _ => Kinds::ANY.into(),
        }
    }
}

/// What is done with the nodes of an operand (§19.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Usage {
    /// Reads their subtrees.
    Absorption,
    /// Reads what is known at their start.
    Inspection,
    /// Returns them.
    Transmission,
    /// Goes anywhere from them.
    Navigation,
}

impl Usage {
    /// The type-determined usage (§19).
    pub fn of_type(ty: Option<&SequenceType>) -> Self {
        match ty.and_then(|t| t.item.as_ref()) {
            None | Some(ItemType::AnyItem | ItemType::Kind(_)) => Self::Navigation,
            Some(ItemType::Atomic(_) | ItemType::Schema(_) | ItemType::Numeric | ItemType::NoValue(_)) => {
                Self::Absorption
            }
            Some(_) => Self::Inspection,
        }
    }
}
