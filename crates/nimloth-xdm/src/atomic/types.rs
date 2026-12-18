//! The built-in atomic type hierarchy (XML Schema 1.1 Part 2 §3, XDM §2.7).

use crate::namespaces;
use crate::qname::QName;

/// A built-in atomic type supported by Nimloth.
///
/// Types that Nimloth recognizes but does not implement yet (for example
/// `xs:date`) are not listed here; see [`AtomicType::is_known_unsupported`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum AtomicType {
    AnyAtomic,
    UntypedAtomic,
    String,
    NormalizedString,
    Token,
    Language,
    NmToken,
    Name,
    NcName,
    Id,
    IdRef,
    Entity,
    AnyUri,
    Boolean,
    Decimal,
    Integer,
    NonPositiveInteger,
    NegativeInteger,
    Long,
    Int,
    Short,
    Byte,
    NonNegativeInteger,
    PositiveInteger,
    UnsignedLong,
    UnsignedInt,
    UnsignedShort,
    UnsignedByte,
    Float,
    Double,
    QName,
    DateTime,
    DateTimeStamp,
    Date,
    Time,
    GYearMonth,
    GYear,
    GMonthDay,
    GDay,
    GMonth,
    Duration,
    YearMonthDuration,
    DayTimeDuration,
    HexBinary,
    Base64Binary,
    /// `xs:NOTATION`: abstract, so only types derived from it have values.
    Notation,
}

/// Every supported atomic type.
pub const ALL_TYPES: [AtomicType; 45] = {
    use AtomicType::*;
    [
        AnyAtomic,
        UntypedAtomic,
        String,
        NormalizedString,
        Token,
        Language,
        NmToken,
        Name,
        NcName,
        Id,
        IdRef,
        Entity,
        AnyUri,
        Boolean,
        Decimal,
        Integer,
        NonPositiveInteger,
        NegativeInteger,
        Long,
        Int,
        Short,
        Byte,
        NonNegativeInteger,
        PositiveInteger,
        UnsignedLong,
        UnsignedInt,
        UnsignedShort,
        UnsignedByte,
        Float,
        Double,
        QName,
        DateTime,
        DateTimeStamp,
        Date,
        Time,
        GYearMonth,
        GYear,
        GMonthDay,
        GDay,
        GMonth,
        Duration,
        YearMonthDuration,
        DayTimeDuration,
        HexBinary,
        Base64Binary,
    ]
};

/// Built-in XSD types that are recognized but not implemented yet.
const KNOWN_UNSUPPORTED: &[&str] = &["NMTOKENS", "IDREFS", "ENTITIES"];

impl AtomicType {
    /// The local name in the XML Schema namespace.
    pub fn local_name(self) -> &'static str {
        use AtomicType::*;
        match self {
            AnyAtomic => "anyAtomicType",
            Notation => "NOTATION",
            UntypedAtomic => "untypedAtomic",
            String => "string",
            NormalizedString => "normalizedString",
            Token => "token",
            Language => "language",
            NmToken => "NMTOKEN",
            Name => "Name",
            NcName => "NCName",
            Id => "ID",
            IdRef => "IDREF",
            Entity => "ENTITY",
            AnyUri => "anyURI",
            Boolean => "boolean",
            Decimal => "decimal",
            Integer => "integer",
            NonPositiveInteger => "nonPositiveInteger",
            NegativeInteger => "negativeInteger",
            Long => "long",
            Int => "int",
            Short => "short",
            Byte => "byte",
            NonNegativeInteger => "nonNegativeInteger",
            PositiveInteger => "positiveInteger",
            UnsignedLong => "unsignedLong",
            UnsignedInt => "unsignedInt",
            UnsignedShort => "unsignedShort",
            UnsignedByte => "unsignedByte",
            Float => "float",
            Double => "double",
            QName => "QName",
            DateTime => "dateTime",
            DateTimeStamp => "dateTimeStamp",
            Date => "date",
            Time => "time",
            GYearMonth => "gYearMonth",
            GYear => "gYear",
            GMonthDay => "gMonthDay",
            GDay => "gDay",
            GMonth => "gMonth",
            Duration => "duration",
            YearMonthDuration => "yearMonthDuration",
            DayTimeDuration => "dayTimeDuration",
            HexBinary => "hexBinary",
            Base64Binary => "base64Binary",
        }
    }

    /// The type name as an `xs:`-prefixed QName.
    pub fn qname(self) -> QName {
        QName::with_prefix(Some("xs"), Some(namespaces::XS), self.local_name())
    }

    /// Looks up a type by its local name in the XML Schema namespace.
    pub fn from_local_name(name: &str) -> Option<AtomicType> {
        ALL_TYPES.iter().copied().find(|t| t.local_name() == name)
    }

    /// Looks up a type by expanded name.
    pub fn from_qname(name: &QName) -> Option<AtomicType> {
        if name.namespace() == Some(namespaces::XS) { Self::from_local_name(name.local_name()) } else { None }
    }

    /// Whether `name` is a built-in XSD type that Nimloth does not support yet.
    pub fn is_known_unsupported(name: &QName) -> bool {
        name.namespace() == Some(namespaces::XS) && KNOWN_UNSUPPORTED.contains(&name.local_name())
    }

    /// The base type, `None` for `xs:anyAtomicType`.
    pub fn parent(self) -> Option<AtomicType> {
        use AtomicType::*;
        Some(match self {
            Notation => AnyAtomic,
            AnyAtomic => return None,
            UntypedAtomic | String | AnyUri | Boolean | Decimal | Float | Double | QName | DateTime | Date | Time
            | GYearMonth | GYear | GMonthDay | GDay | GMonth | Duration | HexBinary | Base64Binary => AnyAtomic,
            DateTimeStamp => DateTime,
            YearMonthDuration | DayTimeDuration => Duration,
            NormalizedString => String,
            Token => NormalizedString,
            Language | NmToken | Name => Token,
            NcName => Name,
            Id | IdRef | Entity => NcName,
            Integer => Decimal,
            NonPositiveInteger | Long | NonNegativeInteger => Integer,
            NegativeInteger => NonPositiveInteger,
            Int => Long,
            Short => Int,
            Byte => Short,
            PositiveInteger | UnsignedLong => NonNegativeInteger,
            UnsignedInt => UnsignedLong,
            UnsignedShort => UnsignedInt,
            UnsignedByte => UnsignedShort,
        })
    }

    /// Whether `self` is `other` or derived from it by restriction.
    pub fn derives_from(self, other: AtomicType) -> bool {
        let mut current = Some(self);
        while let Some(t) = current {
            if t == other {
                return true;
            }
            current = t.parent();
        }
        false
    }

    /// The primitive base type (a direct child of `xs:anyAtomicType`).
    pub fn primitive(self) -> AtomicType {
        let mut t = self;
        while let Some(p) = t.parent() {
            if p == AtomicType::AnyAtomic {
                return t;
            }
            t = p;
        }
        t
    }

    /// Whether the type is numeric (derived from decimal, float or double).
    pub fn is_numeric(self) -> bool {
        matches!(self.primitive(), AtomicType::Decimal | AtomicType::Float | AtomicType::Double)
    }

    /// Whether the type is one of the nine date/time types.
    pub fn is_date_time(self) -> bool {
        use AtomicType::*;
        matches!(self, DateTime | DateTimeStamp | Date | Time | GYearMonth | GYear | GMonthDay | GDay | GMonth)
    }

    /// Whether the type is `xs:duration` or derived from it.
    pub fn is_duration(self) -> bool {
        self.derives_from(AtomicType::Duration)
    }

    /// Whether the type is `xs:integer` or derived from it.
    pub fn is_integer(self) -> bool {
        self.derives_from(AtomicType::Integer)
    }

    /// Inclusive value bounds of integer subtypes.
    pub fn integer_bounds(self) -> (Option<i128>, Option<i128>) {
        use AtomicType::*;
        match self {
            NonPositiveInteger => (None, Some(0)),
            NegativeInteger => (None, Some(-1)),
            Long => (Some(i128::from(i64::MIN)), Some(i128::from(i64::MAX))),
            Int => (Some(i128::from(i32::MIN)), Some(i128::from(i32::MAX))),
            Short => (Some(i128::from(i16::MIN)), Some(i128::from(i16::MAX))),
            Byte => (Some(i128::from(i8::MIN)), Some(i128::from(i8::MAX))),
            NonNegativeInteger => (Some(0), None),
            PositiveInteger => (Some(1), None),
            UnsignedLong => (Some(0), Some(i128::from(u64::MAX))),
            UnsignedInt => (Some(0), Some(i128::from(u32::MAX))),
            UnsignedShort => (Some(0), Some(i128::from(u16::MAX))),
            UnsignedByte => (Some(0), Some(i128::from(u8::MAX))),
            _ => (None, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::AtomicType::*;
    use super::*;

    #[test]
    fn hierarchy() {
        assert!(Byte.derives_from(Integer));
        assert!(Byte.derives_from(Decimal));
        assert!(!Decimal.derives_from(Integer));
        assert!(Id.derives_from(String));
        assert_eq!(UnsignedByte.primitive(), Decimal);
        assert_eq!(Double.primitive(), Double);
        assert!(Integer.is_numeric());
        assert!(!String.is_numeric());
        for t in ALL_TYPES {
            assert_eq!(AtomicType::from_local_name(t.local_name()), Some(t));
            assert!(t.derives_from(AnyAtomic));
        }
    }
}
