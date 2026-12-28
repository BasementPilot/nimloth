//! Values and errors of the data model as [`Value`]s, and back.
//!
//! Strings, untyped values and URIs become strings, booleans booleans, and
//! doubles, floats and integers that are exact as a double numbers. The other
//! items are objects with one letter as their first property:
//!
//! - `i`: an integer as text
//! - `t`: an atomic value: its type, its text `v` and the prefix `p` of a name
//! - `n`: a node: the number of its scope and its place there, then its kind
//!   `k`, its identity `o`, and `l`, `u`, `p` for its name
//! - `a`: an array, a list of sequences
//! - `m`: a map, a list of keys and sequences in turn
//! - `f`: a function: like `n`, then its name and its arity `c`
//!
//! A sequence is a list of items.

use nimloth::{AtomicType, AtomicValue, Error, Item, Node, QName, Result, Sequence, XdmArray, XdmMap};
use nimloth_xdm::atomic::{Integer, cast_from_str};
use nimloth_xdm::chars::{is_ncname, is_xml11_char};

use crate::functions::Thrown;
use crate::request::{name, number, wrong};
use crate::wire::{MAX_DEPTH, Value, begin_list, begin_map, too_deep, write_key, write_text};

const XS: &str = "http://www.w3.org/2001/XMLSchema";

/// The largest integer that has no neighbour that is the same double.
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

/// A response must stay below this size: JavaScript gets a copy.
const MAX_TEXT: usize = 1 << 28;
const MAX_ITEMS: usize = 10_000_000;

/// Converts the items of one response. Nodes and functions stay here:
/// JavaScript gets their number in a scope.
pub(crate) struct Exporter {
    scope: Option<u32>,
    kept: Vec<Item>,
    items: usize,
    text: usize,
}

impl Exporter {
    /// `scope` is the number that the items left in [`Exporter::finish`] will
    /// have.
    pub fn new(scope: u32) -> Self {
        Self { scope: Some(scope), kept: Vec::new(), items: 0, text: 0 }
    }

    /// For the arguments of a function in JavaScript. They cannot have nodes and
    /// functions, as JavaScript would have to ask about them during the request.
    pub fn of_call() -> Self {
        Self { scope: None, kept: Vec::new(), items: 0, text: 0 }
    }

    /// The nodes and functions that the response refers to.
    pub fn finish(self) -> Vec<Item> {
        self.kept
    }

    /// Arrays can contain the same value many times, so that it is small but
    /// what becomes of it is not.
    fn count(&mut self, text: usize) -> Result<()> {
        self.items += 1;
        self.text += text;
        if self.items > MAX_ITEMS || self.text > MAX_TEXT {
            let message = format!("the result has more than {MAX_ITEMS} items or {MAX_TEXT} bytes of text");
            return Err(Error::dynamic_limit(message));
        }
        Ok(())
    }

    /// A string of the response.
    pub fn text(&mut self, text: String) -> Result<Value> {
        self.count(text.len())?;
        Ok(Value::Text(text))
    }

    fn keep(&mut self, item: Item) -> Result<Value> {
        let Some(scope) = self.scope else {
            let what = "nodes and functions as arguments of functions in JavaScript (declare atomic types for them)";
            return Err(Error::unsupported(what));
        };
        self.kept.push(item);
        #[allow(clippy::cast_precision_loss, reason = "there are not that many")]
        let place = (self.kept.len() - 1) as f64;
        Ok(Value::List(vec![Value::Number(f64::from(scope)), Value::Number(place)]))
    }

    /// The items of a sequence, already encoded: there can be millions.
    pub fn sequence(&mut self, sequence: &Sequence) -> Result<Value> {
        let mut out = Vec::new();
        self.nested(sequence, 0, &mut out)?;
        Ok(Value::Encoded(out))
    }

    pub fn node(&mut self, node: &Node) -> Result<Value> {
        let (document, index, attribute) = node.identity();
        let name = node.name();
        let optional = |text: Option<&str>| text.map_or(Value::Null, Value::text);
        self.count(name.map_or(0, |n| n.local_name().len() + n.namespace().map_or(0, str::len)))?;
        let place = self.keep(Item::Node(node.clone()))?;
        Ok(Value::map([
            ("n", place),
            ("k", Value::text(node.kind().name())),
            ("o", Value::text(format!("{document}/{index}/{attribute}"))),
            ("l", optional(name.map(QName::local_name))),
            ("u", optional(name.and_then(QName::namespace))),
            ("p", optional(name.and_then(QName::prefix))),
        ]))
    }

    /// Recursive, but not deeper than [`MAX_DEPTH`]: an array or a map in a
    /// sequence takes three of the levels that [`Value`] has.
    fn nested(&mut self, sequence: &Sequence, depth: usize, out: &mut Vec<u8>) -> Result<()> {
        if 3 * depth + 6 > MAX_DEPTH {
            return Err(too_deep());
        }
        begin_list(out, sequence.len());
        sequence.iter().try_for_each(|item| self.item(item, depth, out))
    }

    fn item(&mut self, item: &Item, depth: usize, out: &mut Vec<u8>) -> Result<()> {
        match item {
            Item::Atomic(value) => return self.atomic(value, out),
            Item::Node(node) => self.node(node)?.write(out),
            Item::Function(function) => {
                self.count(0)?;
                let name = function.name().map_or(Value::Null, |name| Value::Text(name.eqname()));
                let place = self.keep(item.clone())?;
                Value::map([("f", place), ("l", name), ("c", number(function.arity()))]).write(out);
            }
            Item::Array(array) => {
                self.count(0)?;
                begin_map(out, 1);
                write_key(out, "a");
                begin_list(out, array.len());
                for member in array.members() {
                    self.nested(member, depth + 1, out)?;
                }
            }
            Item::Map(map) => {
                self.count(0)?;
                begin_map(out, 1);
                write_key(out, "m");
                begin_list(out, 2 * map.len());
                for (key, value) in map.entries() {
                    self.atomic(key, out)?;
                    self.nested(value, depth + 1, out)?;
                }
            }
        }
        Ok(())
    }

    /// An atomic value. Types that a schema defines are not told apart from
    /// the built-in ones that they are derived from.
    fn atomic(&mut self, value: &AtomicValue, out: &mut Vec<u8>) -> Result<()> {
        let plain = value.plain();
        let (text, prefix) = match plain {
            AtomicValue::String(text, _) | AtomicValue::UntypedAtomic(text) | AtomicValue::AnyUri(text) => {
                self.count(text.len())?;
                write_text(out, text);
                return Ok(());
            }
            AtomicValue::Boolean(value) => return self.small(&Value::Bool(*value), out),
            AtomicValue::Double(value) => return self.small(&Value::Number(*value), out),
            AtomicValue::Float(value) => return self.small(&Value::Number(f64::from(*value)), out),
            AtomicValue::Integer(value, _) => {
                let number = value.to_f64();
                if number.abs() <= MAX_SAFE {
                    return self.small(&Value::Number(number), out);
                }
                let text = value.to_string();
                self.count(text.len())?;
                Value::map([("i", Value::Text(text))]).write(out);
                return Ok(());
            }
            AtomicValue::QName(name) | AtomicValue::Notation(name) => (name.eqname(), name.prefix()),
            _ => (plain.string_value(), None),
        };
        self.count(text.len())?;
        let ty = Value::text(plain.atomic_type().local_name());
        let prefix = prefix.map_or(Value::Null, Value::text);
        Value::map([("t", ty), ("v", Value::Text(text)), ("p", prefix)]).write(out);
        Ok(())
    }

    fn small(&mut self, value: &Value, out: &mut Vec<u8>) -> Result<()> {
        self.count(0)?;
        value.write(out);
        Ok(())
    }

    /// An error and what caused it.
    pub fn error(&mut self, error: &Error) -> Value {
        let mut causes = Vec::new();
        let mut next = Some(error);
        while let Some(error) = next {
            causes.push(error);
            next = error.cause();
        }
        let mut result = Value::Null;
        for error in causes.into_iter().rev() {
            let origin = error.origin();
            let outer = origin.and_then(|o| o.line).and_then(|line| usize::try_from(line).ok());
            // In a stylesheet the location is only that in the expression, and the line is that of the element.
            let location = error.location().filter(|l| outer.is_none_or(|line| line == l.line));
            let line = outer.or(location.map(|l| l.line)).map_or(Value::Null, number);
            // Better no value than none of the error.
            let value = error.value().and_then(|value| self.sequence(value).ok()).unwrap_or(Value::Null);
            result = Value::map([
                ("code", Value::text(error.code().local_name())),
                ("namespace", error.code().namespace().map_or(Value::Null, Value::text)),
                ("reason", Value::text(error.message())),
                ("text", Value::Text(error.to_string())),
                ("category", Value::text(format!("{:?}", error.category()).to_lowercase())),
                ("line", line),
                ("column", location.map_or(Value::Null, |l| number(l.column))),
                ("module", origin.and_then(|o| o.module.as_deref()).map_or(Value::Null, Value::text)),
                ("value", value),
                ("failure", error.source_as::<Thrown>().map_or(Value::Null, |thrown| Value::Number(thrown.0))),
                ("cause", result),
            ]);
        }
        result
    }
}

/// Finds the item with a place in a scope.
pub(crate) type Find<'a> = dyn Fn(&Value) -> Result<Item> + 'a;

/// A sequence from JavaScript: a list, or an item.
pub(crate) fn sequence(value: &Value, find: &Find<'_>) -> Result<Sequence> {
    Ok(match value {
        Value::Null => Sequence::empty(),
        Value::List(items) => {
            Sequence::from_vec(items.iter().map(|value| item(value, find)).collect::<Result<Vec<_>>>()?)
        }
        single => Sequence::one(item(single, find)?),
    })
}

/// An item from JavaScript. Recursive, but a [`Value`] is not deep.
pub(crate) fn item(value: &Value, find: &Find<'_>) -> Result<Item> {
    let atomic = |value: AtomicValue| Ok(Item::Atomic(value));
    match value {
        Value::Bool(value) => atomic(AtomicValue::Boolean(*value)),
        Value::Text(text) => {
            characters(text)?;
            atomic(AtomicValue::string(text.as_str()))
        }
        Value::Number(number) => {
            // What may not be exact, and the negative zero, is a double.
            let exact = number.abs() <= MAX_SAFE && (*number != 0.0 || number.is_sign_positive());
            atomic(match Integer::from_f64_integral(*number).filter(|_| exact) {
                Some(integer) => AtomicValue::Integer(integer, AtomicType::Integer),
                None => AtomicValue::Double(*number),
            })
        }
        Value::Map(entries) => match entries.first().map(|(key, value)| (key.as_str(), value)) {
            Some(("i", Value::Text(text))) => atomic(cast_from_str(text, AtomicType::Integer)?),
            Some(("t", Value::Text(ty))) => atomic(typed(ty, value)?),
            Some(("n" | "f", place)) => find(place),
            Some(("a", Value::List(members))) => {
                let members = members.iter().map(|member| sequence(member, find)).collect::<Result<_>>()?;
                Ok(Item::Array(XdmArray::new(members)))
            }
            Some(("m", Value::List(entries))) => {
                let mut map = XdmMap::new();
                for entry in entries.chunks(2) {
                    let [key, value] = entry else { return Err(wrong("a key has no value")) };
                    let Item::Atomic(key) = item(key, find)? else { return Err(wrong("a key is not atomic")) };
                    map.insert(key, sequence(value, find)?);
                }
                Ok(Item::Map(map))
            }
            _ => Err(wrong("an item is of no known kind")),
        },
        Value::Null | Value::Bytes(_) | Value::List(_) | Value::Encoded(_) => Err(wrong("an item is of no known kind")),
    }
}

/// Strings of the data model consist of characters that XML has (XSD 1.1
/// part 2 §3.3.1), here those of XML 1.1.
fn characters(text: &str) -> Result<()> {
    match text.chars().find(|c| !is_xml11_char(*c)) {
        Some(c) => Err(wrong(&format!("XML does not have the character U+{:04X} of a string", u32::from(c)))),
        None => Ok(()),
    }
}

fn typed(ty: &str, value: &Value) -> Result<AtomicValue> {
    let Some(Value::Text(text)) = value.get("v") else { return Err(wrong("an atomic value has no text")) };
    characters(text)?;
    let ty = AtomicType::from_qname(&QName::new(Some(XS), ty.strip_prefix("xs:").unwrap_or(ty)))
        .ok_or_else(|| wrong(&format!("there is no atomic type xs:{ty}")))?;
    if ty != AtomicType::QName {
        return cast_from_str(text, ty);
    }
    let plain = name(text, &[])?;
    Ok(AtomicValue::QName(match value.get("p") {
        Some(Value::Text(prefix)) if prefix.is_empty() => plain,
        Some(Value::Text(prefix)) if !is_ncname(prefix) => {
            return Err(wrong(&format!("'{prefix}' is not a prefix")));
        }
        // As for fn:QName.
        Some(Value::Text(prefix)) if plain.namespace().is_none() => {
            return Err(wrong(&format!("the name {prefix}:{} has no namespace", plain.local_name())));
        }
        Some(Value::Text(prefix)) => QName::with_prefix(Some(prefix), plain.namespace(), plain.local_name()),
        _ => plain,
    }))
}
