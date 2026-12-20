//! The format of requests and responses: a tag, then the length of what
//! follows as four bytes (little endian) where it is not fixed.

use nimloth::{Error, NimlothCode, Result};

/// Values deeper than this are refused. `js/wire.js` has the same limit.
pub(crate) const MAX_DEPTH: usize = 256;

/// What requests and responses consist of.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `undefined` or `null`.
    Null,
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(f64),
    /// A string.
    Text(String),
    /// A `Uint8Array`.
    Bytes(Vec<u8>),
    /// An array.
    List(Vec<Value>),
    /// The properties of an object, in order.
    Map(Vec<(String, Value)>),
    /// A value of any kind that has been encoded already.
    Encoded(Vec<u8>),
}

impl Value {
    /// An object with these properties.
    pub fn map<const N: usize>(entries: [(&str, Value); N]) -> Value {
        Value::Map(entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
    }

    /// A string.
    pub fn text(text: impl Into<String>) -> Value {
        Value::Text(text.into())
    }

    /// The property `key` of an object.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The bytes of the value.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    /// Recursive, but values are not deeper than [`MAX_DEPTH`].
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        match self {
            Value::Null => out.push(0),
            Value::Bool(false) => out.push(1),
            Value::Bool(true) => out.push(2),
            Value::Number(n) => {
                out.push(3);
                out.extend(n.to_le_bytes());
            }
            Value::Text(text) => write_text(out, text),
            Value::Bytes(bytes) => {
                out.push(5);
                length(out, bytes.len());
                out.extend(bytes);
            }
            Value::List(values) => {
                begin_list(out, values.len());
                values.iter().for_each(|value| value.write(out));
            }
            Value::Map(entries) => {
                begin_map(out, entries.len());
                for (key, value) in entries {
                    write_key(out, key);
                    value.write(out);
                }
            }
            Value::Encoded(bytes) => out.extend(bytes),
        }
    }

    /// Reads a value.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if the bytes are not one value.
    pub fn decode(bytes: &[u8]) -> Result<Value> {
        let mut reader = Reader { bytes };
        let value = reader.value(0)?;
        if reader.bytes.is_empty() { Ok(value) } else { Err(malformed("something follows the value")) }
    }
}

fn length(out: &mut Vec<u8>, length: usize) {
    out.extend(u32::try_from(length).unwrap_or(u32::MAX).to_le_bytes());
}

/// Writes a string.
pub(crate) fn write_text(out: &mut Vec<u8>, text: &str) {
    out.push(4);
    write_key(out, text);
}

/// Begins a list. As many values must follow.
pub(crate) fn begin_list(out: &mut Vec<u8>, values: usize) {
    out.push(6);
    length(out, values);
}

/// Begins an object. As many pairs of keys and values must follow.
pub(crate) fn begin_map(out: &mut Vec<u8>, entries: usize) {
    out.push(7);
    length(out, entries);
}

pub(crate) fn write_key(out: &mut Vec<u8>, key: &str) {
    length(out, key.len());
    out.extend(key.as_bytes());
}

fn malformed(why: &str) -> Error {
    Error::nimloth(NimlothCode::InvalidArgument, format!("the request is malformed: {why}"))
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.bytes.split_at_checked(length).ok_or_else(|| malformed("it ends too early"))?;
        self.bytes = rest;
        Ok(taken)
    }

    fn length(&mut self) -> Result<usize> {
        let mut length = [0; 4];
        length.copy_from_slice(self.take(4)?);
        // More than the bytes that are left cannot be there.
        let length = u32::from_le_bytes(length) as usize;
        if length > self.bytes.len() { Err(malformed("it ends too early")) } else { Ok(length) }
    }

    fn text(&mut self) -> Result<String> {
        let length = self.length()?;
        let text = std::str::from_utf8(self.take(length)?).map_err(|_| malformed("a string is not UTF-8"))?;
        Ok(text.to_owned())
    }

    fn value(&mut self, depth: usize) -> Result<Value> {
        if depth > MAX_DEPTH {
            return Err(too_deep());
        }
        Ok(match self.take(1)? {
            [0] => Value::Null,
            [1] => Value::Bool(false),
            [2] => Value::Bool(true),
            [3] => {
                let mut number = [0; 8];
                number.copy_from_slice(self.take(8)?);
                Value::Number(f64::from_le_bytes(number))
            }
            [4] => Value::Text(self.text()?),
            [5] => {
                let length = self.length()?;
                Value::Bytes(self.take(length)?.to_vec())
            }
            [6] => {
                let length = self.length()?;
                let mut values = Vec::new();
                for _ in 0..length {
                    values.push(self.value(depth + 1)?);
                }
                Value::List(values)
            }
            [7] => {
                let length = self.length()?;
                let mut entries = Vec::new();
                for _ in 0..length {
                    entries.push((self.text()?, self.value(depth + 1)?));
                }
                Value::Map(entries)
            }
            _ => return Err(malformed("there is no such kind of value")),
        })
    }
}

pub(crate) fn too_deep() -> Error {
    Error::limit_of(nimloth_xdm::LimitKind::Depth, format!("values are nested deeper than {MAX_DEPTH} levels"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let value = Value::map([
            ("a", Value::List(vec![Value::Null, Value::Bool(true), Value::Bool(false), Value::Number(-1.5)])),
            ("", Value::text("ä€😀\0")),
            ("b", Value::Bytes(vec![0, 255])),
            ("c", Value::map([])),
        ]);
        assert_eq!(Value::decode(&value.encode()).ok(), Some(value.clone()));
        assert_eq!(value.get("b"), Some(&Value::Bytes(vec![0, 255])));
        assert_eq!((value.get("x"), Value::Null.get("a")), (None, None));
    }

    #[test]
    fn malformed_requests() {
        let value = Value::List(vec![Value::text("abc"), Value::map([("k", Value::Number(1.0))])]).encode();
        for end in 0..value.len() {
            assert!(Value::decode(&value[..end]).is_err_and(|e| e.code().local_name() == "NMLT0005"), "{end}");
        }
        for bytes in [&[8][..], &[0, 0], &[4, 1, 0, 0, 0, 255], &[6, 255, 255, 255, 255], &[5, 2, 0, 0, 0, 1]] {
            assert!(Value::decode(bytes).is_err_and(|e| e.code().local_name() == "NMLT0005"), "{bytes:?}");
        }
        let nested = |depth: usize| {
            let mut bytes = [6, 1, 0, 0, 0].repeat(depth);
            bytes.push(0);
            Value::decode(&bytes)
        };
        assert!(nested(MAX_DEPTH).is_ok());
        assert!(nested(MAX_DEPTH + 1).is_err_and(|e| e.code().local_name() == "NMLT0001"));
    }
}
