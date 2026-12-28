//! The [`AtomicValue`] enum.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use super::format::{format_double, format_float};
use super::{AtomicType, DateTime, Decimal, Duration, Integer};
use crate::qname::QName;
use crate::schema::{AnnotatedValue, SchemaType};

/// An XDM atomic value: a value together with its type annotation.
///
/// Values of derived string and integer types carry their exact type in the
/// second field so that `instance of` and casting observe the annotation.
#[derive(Clone)]
pub enum AtomicValue {
    /// `xs:string` or a type derived from it.
    String(Arc<str>, AtomicType),
    /// `xs:untypedAtomic`.
    UntypedAtomic(Arc<str>),
    /// `xs:anyURI`.
    AnyUri(Arc<str>),
    /// `xs:boolean`.
    Boolean(bool),
    /// `xs:integer` or a type derived from it.
    Integer(Integer, AtomicType),
    /// `xs:decimal`.
    Decimal(Decimal),
    /// `xs:float`.
    Float(f32),
    /// `xs:double`.
    Double(f64),
    /// `xs:QName`.
    QName(QName),
    /// One of the nine date/time types (the tag says which).
    DateTime(Arc<DateTime>, AtomicType),
    /// `xs:duration` or one of its subtypes.
    Duration(Arc<Duration>, AtomicType),
    /// `xs:hexBinary` or `xs:base64Binary`.
    Binary(Arc<[u8]>, AtomicType),
    /// A value of a type derived from `xs:NOTATION`.
    Notation(QName),
    /// A value whose type is user-defined. Operations look through the
    /// annotation with [`AtomicValue::plain`].
    Annotated(Arc<AnnotatedValue>),
}

impl AtomicValue {
    /// An `xs:string`.
    pub fn string(s: impl Into<Arc<str>>) -> Self {
        AtomicValue::String(s.into(), AtomicType::String)
    }

    /// An `xs:untypedAtomic`.
    pub fn untyped(s: impl Into<Arc<str>>) -> Self {
        AtomicValue::UntypedAtomic(s.into())
    }

    /// An `xs:integer`.
    pub fn integer(i: impl Into<Integer>) -> Self {
        AtomicValue::Integer(i.into(), AtomicType::Integer)
    }

    /// The value without a user-defined type annotation: an instance of the
    /// nearest built-in type.
    pub fn plain(&self) -> &AtomicValue {
        match self {
            AtomicValue::Annotated(a) => &a.value,
            other => other,
        }
    }

    /// Like [`AtomicValue::plain`], by value.
    pub fn into_plain(self) -> AtomicValue {
        match self {
            AtomicValue::Annotated(a) => a.value.clone(),
            other => other,
        }
    }

    /// The value annotated with the user-defined type `ty`.
    pub fn annotate(self, ty: &Arc<SchemaType>) -> AtomicValue {
        let value = self.into_plain();
        AtomicValue::Annotated(Arc::new(AnnotatedValue { value, ty: Arc::clone(ty) }))
    }

    /// The full type annotation, user-defined or built-in.
    pub fn schema_type(&self) -> Arc<SchemaType> {
        match self {
            AtomicValue::Annotated(a) => Arc::clone(&a.ty),
            other => SchemaType::of_atomic(other.atomic_type()),
        }
    }

    /// The name of the type for messages.
    pub fn type_name(&self) -> String {
        match self {
            AtomicValue::Annotated(a) => a.ty.describe(),
            other => format!("xs:{}", other.atomic_type().local_name()),
        }
    }

    /// The type annotation; for user-defined types the nearest built-in
    /// type.
    pub fn atomic_type(&self) -> AtomicType {
        match self {
            AtomicValue::Annotated(a) => a.value.atomic_type(),
            AtomicValue::Notation(_) => AtomicType::Notation,
            AtomicValue::String(_, t)
            | AtomicValue::Integer(_, t)
            | AtomicValue::DateTime(_, t)
            | AtomicValue::Duration(_, t)
            | AtomicValue::Binary(_, t) => *t,
            AtomicValue::UntypedAtomic(_) => AtomicType::UntypedAtomic,
            AtomicValue::AnyUri(_) => AtomicType::AnyUri,
            AtomicValue::Boolean(_) => AtomicType::Boolean,
            AtomicValue::Decimal(_) => AtomicType::Decimal,
            AtomicValue::Float(_) => AtomicType::Float,
            AtomicValue::Double(_) => AtomicType::Double,
            AtomicValue::QName(_) => AtomicType::QName,
        }
    }

    /// Whether the value is numeric.
    pub fn is_numeric(&self) -> bool {
        matches!(
            self.plain(),
            AtomicValue::Integer(..) | AtomicValue::Decimal(_) | AtomicValue::Float(_) | AtomicValue::Double(_)
        )
    }

    /// Whether the value is NaN (`xs:float` or `xs:double`).
    pub fn is_nan(&self) -> bool {
        match self.plain() {
            AtomicValue::Float(f) => f.is_nan(),
            AtomicValue::Double(d) => d.is_nan(),
            _ => false,
        }
    }

    /// The string content of string-like values (`xs:string`,
    /// `xs:untypedAtomic`, `xs:anyURI`) without copying.
    pub fn as_str(&self) -> Option<&str> {
        match self.plain() {
            AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => Some(s),
            _ => None,
        }
    }

    /// The value converted to `f64` for numeric values.
    pub fn to_f64(&self) -> Option<f64> {
        match self.plain() {
            AtomicValue::Integer(i, _) => Some(i.to_f64()),
            AtomicValue::Decimal(d) => Some(d.to_f64()),
            AtomicValue::Float(f) => Some(f64::from(*f)),
            AtomicValue::Double(d) => Some(*d),
            _ => None,
        }
    }

    /// The position that a numeric value stands for: a positive integer that is equal to it, if there is one. Numbers of
    /// any length take the same time.
    pub fn to_position(&self) -> Option<i128> {
        let position = match self.plain() {
            AtomicValue::Integer(i, _) => i.to_i128(),
            AtomicValue::Decimal(d) => d.as_integer()?.to_i128(),
            other => other.to_f64().filter(|f| f.fract() == 0.0 && *f < 1.0e30).map(|f| f as i128),
        };
        position.filter(|position| *position >= 1)
    }

    /// The canonical string value (the result of casting to `xs:string`).
    pub fn string_value(&self) -> String {
        self.string_value_cow().into_owned()
    }

    /// The value cast to `xs:string`, which shares the characters of a value that has them.
    pub fn to_xs_string(&self) -> AtomicValue {
        match self.plain() {
            AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => {
                AtomicValue::string(Arc::clone(s))
            }
            other => AtomicValue::string(other.string_value()),
        }
    }

    /// The string value, which is only copied if the value is not stored as a string.
    pub fn string_value_cow(&self) -> Cow<'_, str> {
        Cow::Owned(match self {
            AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) | AtomicValue::AnyUri(s) => {
                return Cow::Borrowed(s);
            }
            AtomicValue::Annotated(a) => return a.value.string_value_cow(),
            AtomicValue::Boolean(b) => return Cow::Borrowed(if *b { "true" } else { "false" }),
            AtomicValue::Notation(q) => q.lexical(),
            AtomicValue::Integer(i, _) => i.to_string(),
            AtomicValue::Decimal(d) => d.to_string(),
            AtomicValue::Float(f) => format_float(*f),
            AtomicValue::Double(d) => format_double(*d),
            AtomicValue::QName(q) => q.lexical(),
            AtomicValue::DateTime(d, t) => d.format(*t),
            AtomicValue::Duration(d, t) => d.format(*t),
            AtomicValue::Binary(b, AtomicType::HexBinary) => super::binary::format_hex(b),
            AtomicValue::Binary(b, _) => super::binary::format_base64(b),
        })
    }
}

impl fmt::Debug for AtomicValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AtomicValue::Annotated(a) => write!(f, "{}({:?})", a.ty.describe(), self.string_value()),
            _ => write!(f, "{}({:?})", self.atomic_type().local_name(), self.string_value()),
        }
    }
}

impl fmt::Display for AtomicValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.string_value())
    }
}

impl From<bool> for AtomicValue {
    fn from(v: bool) -> Self {
        AtomicValue::Boolean(v)
    }
}

impl From<i64> for AtomicValue {
    fn from(v: i64) -> Self {
        AtomicValue::integer(v)
    }
}

impl From<i32> for AtomicValue {
    fn from(v: i32) -> Self {
        AtomicValue::integer(v)
    }
}

impl From<usize> for AtomicValue {
    fn from(v: usize) -> Self {
        AtomicValue::integer(v)
    }
}

impl From<f64> for AtomicValue {
    fn from(v: f64) -> Self {
        AtomicValue::Double(v)
    }
}

impl From<Decimal> for AtomicValue {
    fn from(v: Decimal) -> Self {
        AtomicValue::Decimal(v)
    }
}

impl From<&str> for AtomicValue {
    fn from(v: &str) -> Self {
        AtomicValue::string(v)
    }
}

impl From<String> for AtomicValue {
    fn from(v: String) -> Self {
        AtomicValue::string(v)
    }
}

impl From<QName> for AtomicValue {
    fn from(v: QName) -> Self {
        AtomicValue::QName(v)
    }
}
