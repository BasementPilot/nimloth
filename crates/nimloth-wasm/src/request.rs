//! Reading the parts of a request.

use std::cell::RefCell;

use nimloth::{AtomicType, AtomicValue, DateTime, Error, NimlothCode, QName, Result, XmlVersion};
use nimloth_xdm::atomic::cast_from_str;
use nimloth_xdm::chars::is_ncname;

use crate::wire::Value;

/// The error for requests that make no sense: `nmlt:NMLT0005`.
pub(crate) fn wrong(why: &str) -> Error {
    Error::nimloth(NimlothCode::InvalidArgument, why)
}

/// The properties of a request. Those that nothing asks for are errors.
pub(crate) struct Options<'a> {
    entries: &'a [(String, Value)],
    used: RefCell<Vec<&'a str>>,
}

impl<'a> Options<'a> {
    pub fn new(value: &'a Value) -> Result<Self> {
        match value {
            Value::Map(entries) => Ok(Self { entries, used: RefCell::default() }),
            Value::Null => Ok(Self { entries: &[], used: RefCell::default() }),
            _ => Err(wrong("options must be an object")),
        }
    }

    /// The value of an option, unless it is `undefined` or `null`.
    pub fn value(&self, key: &str) -> Option<&'a Value> {
        let (key, value) = self.entries.iter().find(|(k, _)| k == key)?;
        self.used.borrow_mut().push(key);
        Some(value).filter(|value| **value != Value::Null)
    }

    fn one<T>(&self, key: &str, kind: &str, get: impl FnOnce(&'a Value) -> Option<T>) -> Result<Option<T>> {
        match self.value(key) {
            None => Ok(None),
            Some(value) => get(value).map(Some).ok_or_else(|| wrong(&format!("the option '{key}' must be {kind}"))),
        }
    }

    pub fn text(&self, key: &str) -> Result<Option<&'a str>> {
        self.one(key, "a string", |value| match value {
            Value::Text(text) => Some(text.as_str()),
            _ => None,
        })
    }

    pub fn flag(&self, key: &str) -> Result<Option<bool>> {
        self.one(key, "a boolean", |value| match value {
            Value::Bool(flag) => Some(*flag),
            _ => None,
        })
    }

    /// A whole number between 0 and 2⁵³, such as a number of steps.
    pub fn count(&self, key: &str) -> Result<Option<u64>> {
        self.one(key, "a whole number that is not negative", |value| match value {
            Value::Number(number) => whole(*number),
            _ => None,
        })
    }

    /// Minutes east of UTC.
    pub fn minutes(&self, key: &str) -> Result<Option<i16>> {
        self.one(key, "a whole number of minutes between -840 and 840", |value| match value {
            #[allow(clippy::cast_possible_truncation, reason = "it is small enough")]
            Value::Number(n) if n.fract() == 0.0 && n.abs() <= 840.0 => Some(*n as i16),
            _ => None,
        })
    }

    pub fn list(&self, key: &str) -> Result<&'a [Value]> {
        Ok(self.one(key, "an array", list)?.unwrap_or(&[]))
    }

    pub fn map(&self, key: &str) -> Result<&'a [(String, Value)]> {
        let entries = self.one(key, "an object", |value| match value {
            Value::Map(entries) => Some(entries.as_slice()),
            _ => None,
        })?;
        Ok(entries.unwrap_or(&[]))
    }

    /// The strings of an object, such as namespaces by prefix.
    pub fn texts(&self, key: &str) -> Result<Vec<(&'a str, &'a str)>> {
        let texts = self.map(key)?.iter().map(|(name, value)| match value {
            Value::Text(text) => Ok((name.as_str(), text.as_str())),
            _ => Err(wrong(&format!("the values of the option '{key}' must be strings"))),
        });
        texts.collect()
    }

    /// The strings of an array, such as names of variables.
    pub fn names(&self, key: &str) -> Result<Vec<&'a str>> {
        let names = self.list(key)?.iter().map(|value| match value {
            Value::Text(text) => Ok(text.as_str()),
            _ => Err(wrong(&format!("the option '{key}' must be an array of strings"))),
        });
        names.collect()
    }

    /// Refuses options that nobody has asked for: they are misspelled or have
    /// no effect here.
    pub fn finish(self) -> Result<()> {
        let used = self.used.into_inner();
        match self.entries.iter().find(|(key, value)| *value != Value::Null && !used.contains(&key.as_str())) {
            Some((key, _)) => Err(wrong(&format!("there is no option '{key}' here"))),
            None => Ok(()),
        }
    }
}

pub(crate) fn number(n: usize) -> Value {
    Value::Number(f64::from(u32::try_from(n).unwrap_or(u32::MAX)))
}

/// The option `now`, an `xs:dateTime`.
pub(crate) fn date_time(options: &Options<'_>) -> Result<Option<DateTime>> {
    let Some(text) = options.text("now")? else { return Ok(None) };
    match cast_from_str(text, AtomicType::DateTime)? {
        AtomicValue::DateTime(value, _) => Ok(Some(DateTime::clone(&value))),
        _ => Err(wrong("the option 'now' is no date and time")),
    }
}

/// The version of XML that a program follows.
pub(crate) fn xml_version(options: &Options<'_>) -> Result<XmlVersion> {
    options.text("xmlVersion")?.map_or(Ok(XmlVersion::V1_0), str::parse)
}

/// The text of a query, which can also be given as bytes. It can have the
/// characters of `version`.
pub(crate) fn source_text(options: &Options<'_>, key: &str, version: XmlVersion) -> Result<Option<String>> {
    match options.value(key) {
        Some(Value::Text(text)) => Ok(Some(text.clone())),
        Some(Value::Bytes(bytes)) => nimloth::xquery::decode(bytes, version).map(Some),
        None => Ok(None),
        Some(_) => Err(wrong(&format!("the option '{key}' must be a string or bytes"))),
    }
}

/// The text of a file as bytes. A JavaScript string has no encoding any
/// more: if an XML declaration names one, it becomes UTF-8.
pub(crate) fn utf8(text: &str) -> Vec<u8> {
    match declared_encoding(text) {
        // With spaces to have the same length, so that the rest stays where
        // it is.
        Some((start, end)) if !text[start..end].eq_ignore_ascii_case("UTF-8") => {
            let spaces = " ".repeat((end - start).saturating_sub("UTF-8".len()));
            let (quote, rest) = text[end..].split_at(1);
            format!("{}UTF-8{quote}{spaces}{rest}", &text[..start]).into_bytes()
        }
        _ => text.as_bytes().to_vec(),
    }
}

/// Where the XML declaration has the name of the encoding.
fn declared_encoding(text: &str) -> Option<(usize, usize)> {
    let rest = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let rest = rest.strip_prefix("<?xml").filter(|rest| rest.starts_with([' ', '\t', '\r', '\n']))?;
    let end = text.len() - rest.len() + rest.find("?>")?;
    let value = rest.split_once("?>")?.0;
    let value = &value[value.find("encoding")? + "encoding".len()..];
    let value = value.trim_start().strip_prefix('=')?.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let length = value[1..].find(quote)?;
    let start = end - value.len() + 1;
    Some((start, start + length))
}

pub(crate) fn list(value: &Value) -> Option<&[Value]> {
    match value {
        Value::List(values) => Some(values),
        _ => None,
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "it is small enough and positive")]
pub(crate) fn whole(number: f64) -> Option<u64> {
    (number.fract() == 0.0 && (0.0..=9_007_199_254_740_992.0).contains(&number)).then_some(number as u64)
}

/// A name as `local`, `prefix:local` or `Q{uri}local`.
pub(crate) fn name(text: &str, namespaces: &[(&str, &str)]) -> Result<QName> {
    let invalid = || wrong(&format!("'{text}' is not a name"));
    if let Some((uri, local)) = text.strip_prefix("Q{").and_then(|rest| rest.split_once('}')) {
        if !is_ncname(local) || uri.contains('{') {
            return Err(invalid());
        }
        return Ok(QName::new(Some(uri).filter(|uri| !uri.is_empty()), local));
    }
    match text.split_once(':') {
        None if is_ncname(text) => Ok(QName::local(text)),
        Some((prefix, local)) if is_ncname(prefix) && is_ncname(local) => {
            match namespaces.iter().find(|(known, _)| *known == prefix) {
                Some((_, uri)) => Ok(QName::with_prefix(Some(prefix), Some(uri), local)),
                None => Err(wrong(&format!("the prefix of '{text}' is not declared"))),
            }
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_checked() {
        let value = Value::map([
            ("a", Value::text("x")),
            ("b", Value::Number(3.0)),
            ("c", Value::Number(-1.5)),
            ("d", Value::Null),
        ]);
        let Ok(options) = Options::new(&value) else { panic!() };
        assert_eq!(options.text("a").ok(), Some(Some("x")));
        assert_eq!(options.count("b").ok(), Some(Some(3)));
        assert_eq!(options.text("none").ok(), Some(None));
        for error in [options.count("c").err(), options.minutes("c").err(), options.flag("a").err()] {
            assert!(error.is_some_and(|e| e.code().local_name() == "NMLT0005"));
        }
        assert!(options.finish().is_ok());
        let Ok(options) = Options::new(&value) else { panic!() };
        assert!(options.finish().is_err_and(|e| e.message().contains("'a'")));
        assert!(Options::new(&Value::Bool(true)).is_err());
    }

    #[test]
    fn encodings_of_strings() {
        for (text, expected) in [
            ("<a/>", "<a/>"),
            ("<?xml version='1.0'?><a encoding='x'/>", "<?xml version='1.0'?><a encoding='x'/>"),
            ("<?xml version='1.0' encoding='utf-8'?>ä", "<?xml version='1.0' encoding='utf-8'?>ä"),
            ("<?xml encoding = \"ISO-8859-1\" ?>ä", "<?xml encoding = \"UTF-8\"      ?>ä"),
            ("\u{FEFF}<?xml encoding='a'?>ä", "\u{FEFF}<?xml encoding='UTF-8'?>ä"),
            ("<?xml-model encoding='a'?>", "<?xml-model encoding='a'?>"),
            ("<?xml encoding='a?>", "<?xml encoding='a?>"),
        ] {
            assert_eq!(String::from_utf8(utf8(text)).ok().as_deref(), Some(expected), "{text}");
        }
    }

    #[test]
    fn names() {
        let namespaces = [("p", "urn:p")];
        assert_eq!(name("a", &[]).ok(), Some(QName::local("a")));
        assert_eq!(name("p:a", &namespaces).ok(), Some(QName::new(Some("urn:p"), "a")));
        assert_eq!(name("Q{urn:q}a", &[]).ok(), Some(QName::new(Some("urn:q"), "a")));
        assert_eq!(name("Q{}a", &[]).ok(), Some(QName::local("a")));
        for bad in ["", "1", "a b", "q:a", "a:b:c", "Q{urn:q}", "Q{a{b}c", ":a"] {
            assert!(name(bad, &namespaces).is_err_and(|e| e.code().local_name() == "NMLT0005"), "{bad}");
        }
    }
}
