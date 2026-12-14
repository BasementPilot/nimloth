//! Function signatures.

use std::fmt;

use pegnix_xdm::types::{ItemType, KindTest, NodeNameTest, Occurrence, SequenceType};
use pegnix_xdm::{AtomicType, QName};

/// The signature of a function: name, parameter types and result type.
///
/// A variadic signature (such as `fn:concat`) repeats its last parameter
/// type for any number of further arguments.
#[derive(Clone, Debug)]
pub struct FunctionSignature {
    /// The expanded function name.
    pub name: QName,
    /// Declared parameter types.
    pub params: Vec<SequenceType>,
    /// Whether the last parameter may repeat.
    pub variadic: bool,
    /// The declared result type.
    pub return_type: SequenceType,
}

impl FunctionSignature {
    /// Creates a fixed-arity signature.
    pub fn new(name: QName, params: Vec<SequenceType>, return_type: SequenceType) -> Self {
        Self { name, params, variadic: false, return_type }
    }

    /// The minimum and (if bounded) maximum arity.
    pub fn arity_range(&self) -> (usize, Option<usize>) {
        let n = self.params.len();
        (n, if self.variadic { None } else { Some(n) })
    }

    /// Whether the function can be called with `arity` arguments.
    pub fn accepts_arity(&self, arity: usize) -> bool {
        let (min, max) = self.arity_range();
        arity >= min && max.is_none_or(|m| arity <= m)
    }

    /// The declared type of argument `index`.
    pub fn param_type(&self, index: usize) -> Option<&SequenceType> {
        self.params.get(index).or_else(|| if self.variadic { self.params.last() } else { None })
    }
}

impl fmt::Display for FunctionSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}(", self.name)?;
        for (i, p) in self.params.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{p}")?;
        }
        if self.variadic {
            f.write_str(", ...")?;
        }
        write!(f, ") as {}", self.return_type)
    }
}

/// Parses the small sequence-type notation used to declare built-in
/// signatures, for example `"xs:string?"`, `"item()*"` or `"node()"`.
///
/// Returns `None` for notation outside the supported vocabulary.
pub fn parse_sequence_type(text: &str) -> Option<SequenceType> {
    let text = text.trim();
    if text == "empty-sequence()" {
        return Some(SequenceType::EMPTY);
    }
    let (base, occurrence) = match text.as_bytes().last() {
        Some(b'?') => (&text[..text.len() - 1], Occurrence::Optional),
        Some(b'*') => (&text[..text.len() - 1], Occurrence::ZeroOrMore),
        Some(b'+') => (&text[..text.len() - 1], Occurrence::OneOrMore),
        _ => (text, Occurrence::One),
    };
    let any_name = NodeNameTest { name: None, type_name: None, nillable: false };
    let item = match base {
        "item()" => ItemType::AnyItem,
        "node()" => ItemType::Kind(KindTest::AnyNode),
        "element()" => ItemType::Kind(KindTest::Element(any_name)),
        "attribute()" => ItemType::Kind(KindTest::Attribute(any_name)),
        "document-node()" => ItemType::Kind(KindTest::Document(None)),
        "text()" => ItemType::Kind(KindTest::Text),
        "comment()" => ItemType::Kind(KindTest::Comment),
        "xs:numeric" => ItemType::Numeric,
        other => ItemType::Atomic(AtomicType::from_local_name(other.strip_prefix("xs:")?)?),
    };
    Some(SequenceType::new(item, occurrence))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notation() {
        assert_eq!(parse_sequence_type("xs:string?").unwrap().to_string(), "xs:string?");
        assert_eq!(parse_sequence_type("item()*").unwrap().to_string(), "item()*");
        assert_eq!(parse_sequence_type("node()").unwrap().to_string(), "node()");
        assert!(parse_sequence_type("xs:bogus").is_none());
        assert!(parse_sequence_type("map(*)").is_none());
    }
}
