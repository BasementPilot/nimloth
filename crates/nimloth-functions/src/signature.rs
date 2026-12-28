//! Function signatures.

use std::fmt;

use nimloth_xdm::types::{FunctionTest, ItemType, KindTest, NodeNameTest, Occurrence, SequenceType};
use nimloth_xdm::{AtomicType, QName, namespaces};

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
/// signatures, for example `"xs:string?"`, `"item()*"`, `"map(*)"` or
/// `"function(item(), item()*) as item()*"`.
///
/// Returns `None` for notation outside the supported vocabulary.
pub fn parse_sequence_type(text: &str) -> Option<SequenceType> {
    let text = text.trim();
    if text == "empty-sequence()" {
        return Some(SequenceType::EMPTY);
    }
    // `function(...) as R` is one item type: a trailing indicator belongs to
    // R. An occurrence on a typed function needs parentheses, as in XPath.
    if text.starts_with("function(") && text.contains(") as ") {
        return Some(SequenceType::new(parse_item_type(text)?, Occurrence::One));
    }
    let (base, occurrence) = match text.as_bytes().last() {
        Some(b'?') => (&text[..text.len() - 1], Occurrence::Optional),
        Some(b'*') if !text.ends_with("(*)") => (&text[..text.len() - 1], Occurrence::ZeroOrMore),
        Some(b'+') => (&text[..text.len() - 1], Occurrence::OneOrMore),
        _ => (text, Occurrence::One),
    };
    let base = base.trim();
    let base = match base.strip_prefix('(').and_then(|b| b.strip_suffix(')')) {
        Some(inner) if inner.starts_with("function(") => inner,
        _ => base,
    };
    Some(SequenceType::new(parse_item_type(base)?, occurrence))
}

/// Splits `a, b, c` at top-level commas.
fn split_top_level(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    let last = s[start..].trim();
    if !last.is_empty() {
        parts.push(last);
    }
    parts
}

fn parse_item_type(base: &str) -> Option<ItemType> {
    let any_name = NodeNameTest { name: None, type_name: None, ty: None, nillable: false };
    Some(match base {
        "item()" => ItemType::AnyItem,
        "node()" => ItemType::Kind(KindTest::AnyNode),
        "element()" => ItemType::Kind(KindTest::Element(any_name)),
        "attribute()" => ItemType::Kind(KindTest::Attribute(any_name)),
        "element(fn:analyze-string-result)" => {
            let name = QName::with_prefix(Some("fn"), Some(namespaces::FN), "analyze-string-result");
            ItemType::Kind(KindTest::Element(NodeNameTest { name: Some(name), ..any_name }))
        }
        "document-node()" => ItemType::Kind(KindTest::Document(None)),
        "document-node(element(*))" => ItemType::Kind(KindTest::Document(Some(Box::new(KindTest::Element(any_name))))),
        "text()" => ItemType::Kind(KindTest::Text),
        "comment()" => ItemType::Kind(KindTest::Comment),
        "xs:numeric" => ItemType::Numeric,
        "function(*)" => ItemType::AnyFunction,
        "map(*)" => ItemType::AnyMap,
        "array(*)" => ItemType::AnyArray,
        other if other.starts_with("function(") => {
            let (params, result) = other.strip_prefix("function(")?.rsplit_once(") as ")?;
            let params = split_top_level(params).into_iter().map(parse_sequence_type).collect::<Option<Vec<_>>>()?;
            ItemType::TypedFunction(Box::new(FunctionTest { params, result: parse_sequence_type(result)? }))
        }
        other if other.starts_with("array(") => {
            ItemType::TypedArray(Box::new(parse_sequence_type(other.strip_prefix("array(")?.strip_suffix(')')?)?))
        }
        other if other.starts_with("map(") => {
            let inner = other.strip_prefix("map(")?.strip_suffix(')')?;
            let parts = split_top_level(inner);
            let [key, value] = parts.as_slice() else {
                return None;
            };
            let key = AtomicType::from_local_name(key.strip_prefix("xs:")?)?;
            ItemType::TypedMap(Box::new((ItemType::Atomic(key), parse_sequence_type(value)?)))
        }
        other => ItemType::Atomic(AtomicType::from_local_name(other.strip_prefix("xs:")?)?),
    })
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
        assert_eq!(parse_sequence_type("map(*)").unwrap().to_string(), "map(*)");
        assert_eq!(
            parse_sequence_type("function(item(), item()*) as item()*").unwrap().to_string(),
            "function(item(), item()*) as item()*"
        );
        let f = parse_sequence_type("function(item()) as xs:boolean?").unwrap();
        assert_eq!(f.occurrence, Occurrence::One);
        let Some(ItemType::TypedFunction(test)) = &f.item else { panic!("not a function type") };
        assert_eq!(test.result.occurrence, Occurrence::Optional);
        let f = parse_sequence_type("function(item()*) as item()*").unwrap();
        assert_eq!(f.occurrence, Occurrence::One);
        let f = parse_sequence_type("(function(item()) as item())?").unwrap();
        assert_eq!(f.occurrence, Occurrence::Optional);
        assert_eq!(parse_sequence_type("array(*)?").unwrap().to_string(), "array(*)?");
        assert_eq!(
            parse_sequence_type("map(xs:anyAtomicType, item()*)").unwrap().to_string(),
            "map(xs:anyAtomicType, item()*)"
        );
    }
}
