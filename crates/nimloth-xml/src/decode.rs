//! Encoding detection and input preparation (XML 1.0 §4.3.3, Appendix F,
//! §2.11 line-end handling).

pub(crate) use nimloth_xdm::XmlVersion as Version;
use nimloth_xdm::chars::{is_xml_char, is_xml_whitespace, is_xml11_char, is_xml11_restricted_char};
use nimloth_xdm::{Error, Location, NimlothCode, Result};

use crate::encodings::{decode_legacy, decode_utf32};

pub(crate) fn malformed(message: impl Into<String>) -> Error {
    Error::nimloth(NimlothCode::MalformedXml, message)
}

/// The names of UTF-32.
pub(crate) const UTF32_BE: &[&str] = &["UTF-32", "UTF-32BE", "ISO-10646-UCS-4"];
pub(crate) const UTF32_LE: &[&str] = &["UTF-32", "UTF-32LE", "ISO-10646-UCS-4"];

/// Decodes raw bytes to a string, honoring byte order marks and the
/// encoding declaration. The result does not contain the mark.
pub(crate) fn decode(bytes: &[u8]) -> Result<String> {
    let (text, names): (String, &[&str]) = match bytes {
        // Before UTF-16, whose mark is the beginning of that of UTF-32.
        [0x00, 0x00, 0xFE, 0xFF, rest @ ..] => (utf32(rest, true)?, UTF32_BE),
        [0xFF, 0xFE, 0x00, 0x00, rest @ ..] => (utf32(rest, false)?, UTF32_LE),
        [0x00, 0x00, 0x00, 0x3C, ..] => (utf32(bytes, true)?, UTF32_BE),
        [0x3C, 0x00, 0x00, 0x00, ..] => (utf32(bytes, false)?, UTF32_LE),
        [0xEF, 0xBB, 0xBF, rest @ ..] => (utf8(rest)?, &["UTF-8", "UTF8"]),
        [0xFE, 0xFF, rest @ ..] => (utf16(rest, true)?, &["UTF-16", "UTF-16BE", "ISO-10646-UCS-2"]),
        [0xFF, 0xFE, rest @ ..] => (utf16(rest, false)?, &["UTF-16", "UTF-16LE", "ISO-10646-UCS-2"]),
        [0x00, 0x3C, 0x00, 0x3F, ..] => (utf16(bytes, true)?, &["UTF-16", "UTF-16BE", "ISO-10646-UCS-2"]),
        [0x3C, 0x00, 0x3F, 0x00, ..] => (utf16(bytes, false)?, &["UTF-16", "UTF-16LE", "ISO-10646-UCS-2"]),
        _ => return decode_declared(bytes),
    };
    check_declared(&text, names)?;
    Ok(text)
}

/// Compares the declared encoding with the names of the one that the document
/// has (§4.3.3: another one is a fatal error).
pub(crate) fn check_declared(text: &str, names: &[&str]) -> Result<()> {
    match declared_encoding(text.as_bytes())? {
        Some(name) if !names.contains(&name.as_str()) => {
            let actual = names.first().copied().unwrap_or_default();
            Err(malformed(format!("the declared encoding '{name}' is not that of the document ({actual})")))
        }
        _ => Ok(()),
    }
}

/// Decodes an ASCII-compatible encoding.
fn decode_declared(bytes: &[u8]) -> Result<String> {
    match declared_encoding(bytes)?.as_deref() {
        None | Some("UTF-8" | "UTF8") => utf8(bytes),
        // Text in one of these does not begin like text of this encoding.
        Some(name @ ("UTF-16" | "UTF-16BE" | "UTF-16LE" | "UTF-32" | "UTF-32BE" | "UTF-32LE")) => {
            Err(not_declared(name))
        }
        Some(name) => match decode_legacy(name, bytes) {
            Some(text) => text.map_err(|i| malformed(format!("the byte at offset {i} is no character in {name}"))),
            None => Err(Error::unsupported(format!("unsupported encoding '{name}'"))),
        },
    }
}

pub(crate) fn not_declared(name: &str) -> Error {
    malformed(format!("the declared encoding '{name}' is not that of the document"))
}

/// Why a text resource cannot be decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undecodable {
    /// The bytes are no text in this encoding.
    Invalid(String),
    /// There is no support for this encoding.
    Unsupported(String),
}

impl std::fmt::Display for Undecodable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(name) => write!(f, "the resource is not valid {name}"),
            Self::Unsupported(name) => write!(f, "unsupported encoding {name}"),
        }
    }
}

impl std::error::Error for Undecodable {}

/// Decodes a text that is no XML: with `encoding` if given, otherwise by its
/// byte order mark, and as UTF-8 without one. The result has no mark, and
/// comes with the name of the encoding. All characters are possible, also
/// those that XML does not permit.
///
/// # Errors
///
/// The encoding is not supported, or the bytes do not conform to it.
pub fn decode_text(bytes: &[u8], encoding: Option<&str>) -> std::result::Result<(String, String), Undecodable> {
    let requested = encoding.map(|e| e.trim().to_ascii_uppercase().replace('_', "-"));
    let utf16 = requested.as_deref().is_none_or(|e| e.starts_with("UTF-16"));
    let utf8 = requested.as_deref().is_none_or(|e| matches!(e, "UTF-8" | "UTF8"));
    let (bytes, name) = match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] if utf8 => (rest, "UTF-8".to_owned()),
        [0xFF, 0xFE, rest @ ..] if utf16 => (rest, "UTF-16LE".to_owned()),
        [0xFE, 0xFF, rest @ ..] if utf16 => (rest, "UTF-16BE".to_owned()),
        _ => (bytes, requested.unwrap_or_else(|| "UTF-8".to_owned())),
    };
    let invalid = |name: &str| Undecodable::Invalid(name.to_owned());
    let text = match name.as_str() {
        "UTF-8" | "UTF8" => String::from_utf8(bytes.to_vec()).map_err(|_| invalid("UTF-8"))?,
        "UTF-16" | "UTF-16BE" | "UTF-16LE" => {
            utf16_text(bytes, !name.ends_with("LE")).ok_or_else(|| invalid("UTF-16"))?
        }
        "UTF-32" | "UTF-32BE" | "UTF-32LE" => {
            let (bytes, big_endian) = match bytes {
                [0x00, 0x00, 0xFE, 0xFF, rest @ ..] if name != "UTF-32LE" => (rest, true),
                [0xFF, 0xFE, 0x00, 0x00, rest @ ..] if name != "UTF-32BE" => (rest, false),
                _ => (bytes, name != "UTF-32LE"),
            };
            decode_utf32(bytes, big_endian).map_err(|_| invalid("UTF-32"))?
        }
        other => match decode_legacy(other, bytes) {
            Some(text) => text.map_err(|_| invalid(other))?,
            None => return Err(Undecodable::Unsupported(name)),
        },
    };
    Ok((text, name))
}

fn utf32(bytes: &[u8], big_endian: bool) -> Result<String> {
    decode_utf32(bytes, big_endian).map_err(|i| malformed(format!("invalid UTF-32 at byte offset {i}")))
}

fn utf8(bytes: &[u8]) -> Result<String> {
    String::from_utf8(bytes.to_vec())
        .map_err(|e| malformed(format!("invalid UTF-8 at byte offset {}", e.utf8_error().valid_up_to())))
}

fn utf16(bytes: &[u8], big_endian: bool) -> Result<String> {
    utf16_text(bytes, big_endian).ok_or_else(|| malformed("invalid or truncated UTF-16 input"))
}

fn utf16_text(bytes: &[u8], big_endian: bool) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units = bytes
        .chunks_exact(2)
        .map(|c| if big_endian { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) });
    char::decode_utf16(units).collect::<std::result::Result<String, _>>().ok()
}

/// Reads the encoding pseudo-attribute of an ASCII-compatible XML
/// declaration, upper-cased.
pub(crate) fn declared_encoding(bytes: &[u8]) -> Result<Option<String>> {
    let Some(name) = encoding_attribute(bytes) else { return Ok(None) };
    // `EncName ::= [A-Za-z] ([A-Za-z0-9._] | '-')*`
    let valid = name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    match valid {
        true => Ok(Some(name.to_ascii_uppercase())),
        false => Err(malformed(format!("invalid encoding name '{name}' in the XML declaration"))),
    }
}

fn encoding_attribute(bytes: &[u8]) -> Option<&str> {
    // Other names, such as `<?xml-model`, are processing instructions.
    let rest = bytes.strip_prefix(b"<?xml").filter(|r| matches!(r.first(), Some(b' ' | b'\t' | b'\r' | b'\n')))?;
    let end = rest.windows(2).position(|w| w == b"?>")?;
    let decl = std::str::from_utf8(&rest[..end]).ok()?;
    let after = &decl[decl.find("encoding")? + "encoding".len()..];
    let after = after.trim_start().strip_prefix('=')?.trim_start();
    let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let value = &after[1..];
    value.find(quote).map(|close| &value[..close])
}

/// The XML or text declaration at the start of a text, without its end.
fn declaration(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("<?xml").filter(|r| r.starts_with(is_xml_whitespace))?;
    rest.find("?>").map(|end| &rest[..end])
}

/// The version that the text claims. Others than 1.1 are treated as 1.0
/// (XML 1.0 §2.8).
pub(crate) fn declared_version(text: &str) -> Version {
    let is_1_1 = declaration(text).is_some_and(|d| {
        let value = d.trim_start_matches(is_xml_whitespace).strip_prefix("version");
        let value = value.and_then(|v| v.trim_start_matches(is_xml_whitespace).strip_prefix('='));
        value.map(|v| v.trim_start_matches(is_xml_whitespace)).is_some_and(|v| {
            v.strip_prefix("'1.1").is_some_and(|r| r.starts_with('\''))
                || v.strip_prefix("\"1.1").is_some_and(|r| r.starts_with('"'))
        })
    });
    if is_1_1 { Version::V1_1 } else { Version::V1_0 }
}

/// Normalizes line endings (`\r\n` and `\r` become `\n`; in XML 1.1 also
/// U+0085, U+2028 and `\r` before U+0085) and verifies that every character
/// may be there.
///
/// `document` is the version of the document that refers to this entity, and
/// `None` for the document itself. Its rules count for all entities, and
/// none may have a later version (XML 1.1 §4.3.4).
pub(crate) fn prepare(text: &str, document: Option<Version>) -> Result<(String, Version)> {
    let declared = declared_version(text);
    if document == Some(Version::V1_0) && declared == Version::V1_1 {
        return Err(malformed("an XML 1.0 document cannot refer to an XML 1.1 entity"));
    }
    let version = document.unwrap_or(declared);
    let mut at = Location { line: 1, column: 1 };
    if !verify(text, version, head_length(text, version), &mut at)? {
        return Ok((text.to_owned(), version));
    }
    let mut out = String::with_capacity(text.len());
    convert(text, version, &mut out);
    Ok((out, version))
}

/// How much of the text of a document must not have the line ends that are new
/// in XML 1.1: there, they are a fatal error (XML 1.1 §2.11).
pub(crate) fn head_length(text: &str, version: Version) -> usize {
    if version != Version::V1_1 {
        return 0;
    }
    declaration(text).map_or(0, |d| d.len() + "<?xml".len())
}

/// Whether a character is a line end only in XML 1.1.
fn is_later_line_end(c: char, version: Version) -> bool {
    version == Version::V1_1 && matches!(c, '\u{85}' | '\u{2028}')
}

/// Checks the characters of a text that starts at `at`, and goes on from there.
/// The result is whether there are line ends to be converted. `head` is that of
/// [`head_length`].
pub(crate) fn verify(text: &str, version: Version, head: usize, at: &mut Location) -> Result<bool> {
    let Location { mut line, mut column } = *at;
    let mut convert = false;
    let mut i = 0;
    loop {
        // Runs of printable ASCII are fine in every version.
        let rest = text.get(i..).unwrap_or_default();
        let plain = rest.bytes().position(|b| !matches!(b, b' '..=b'~')).unwrap_or(rest.len());
        column += plain;
        i += plain;
        let Some(c) = rest.get(plain..).and_then(|rest| rest.chars().next()) else { break };
        let is_line_end = is_later_line_end(c, version);
        let allowed = match version {
            Version::V1_0 => is_xml_char(c),
            Version::V1_1 => is_xml11_char(c) && !is_xml11_restricted_char(c) && (i >= head || !is_line_end),
        };
        if !allowed {
            return Err(
                malformed(format!("illegal character U+{:04X}", u32::from(c))).with_location(Location { line, column })
            );
        }
        // One that is followed by another line end is a part of it.
        let is_return = c == '\r'
            && !matches!(
                (version, rest.as_bytes().get(plain + 1..)),
                (_, Some([b'\n', ..])) | (Version::V1_1, Some([0xC2, 0x85, ..]))
            );
        convert |= c == '\r' || is_line_end;
        if c == '\n' || is_line_end || is_return {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
        i += c.len_utf8();
    }
    *at = Location { line, column };
    Ok(convert)
}

/// Adds a text with normalized line ends.
pub(crate) fn convert(text: &str, version: Version, out: &mut String) {
    let later = version == Version::V1_1;
    let mut characters = text.chars().peekable();
    while let Some(c) = characters.next() {
        if c == '\r' {
            if characters.peek().is_some_and(|n| *n == '\n' || (later && *n == '\u{85}')) {
                characters.next();
            }
            out.push('\n');
        } else {
            out.push(if is_later_line_end(c, version) { '\n' } else { c });
        }
    }
}

/// A document that is already decoded, as bytes for the parser. A string has no
/// encoding any more: if an XML declaration names one, it becomes UTF-8.
pub fn text_as_bytes(text: &str) -> Vec<u8> {
    match encoding_name(text) {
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
fn encoding_name(text: &str) -> Option<(usize, usize)> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings() {
        assert_eq!(decode(b"\xEF\xBB\xBF<a/>").unwrap(), "<a/>");
        assert_eq!(decode(b"\xFF\xFE<\x00a\x00/\x00>\x00").unwrap(), "<a/>");
        assert_eq!(decode(b"\xFE\xFF\x00<\x00a\x00/\x00>").unwrap(), "<a/>");
        assert_eq!(
            decode(b"<?xml version='1.0' encoding='ISO-8859-1'?><a>\xE4</a>").unwrap(),
            "<?xml version='1.0' encoding='ISO-8859-1'?><a>\u{e4}</a>"
        );
        assert_eq!(
            decode(b"<?xml version='1.0' encoding='Windows-1252'?><a>\x80</a>").unwrap(),
            "<?xml version='1.0' encoding='Windows-1252'?><a>\u{20AC}</a>"
        );
        // UTF-32 with and without a mark, in both orders.
        for big in [true, false] {
            let encode = |text: &str| -> Vec<u8> {
                let unit = |c: char| if big { u32::from(c).to_be_bytes() } else { u32::from(c).to_le_bytes() };
                text.chars().flat_map(unit).collect()
            };
            let name = if big { "UTF-32BE" } else { "utf-32le" };
            let text = format!("<?xml version='1.0' encoding='{name}'?><a>\u{1F600}</a>");
            assert_eq!(decode(&encode(&text)).unwrap(), text);
            assert_eq!(decode(&encode("\u{FEFF}<a/>")).unwrap(), "<a/>");
            assert!(decode(&encode("\u{FEFF}<?xml version='1.0' encoding='UTF-16'?><a/>")).is_err());
            assert!(decode(&encode("<a/>")[..15]).is_err());
        }
        // Only the first mark is one.
        assert_eq!(decode(b"\xFF\xFE\xFF\xFEa\x00").unwrap(), "\u{FEFF}a");
        let code = |bytes: &[u8]| decode(bytes).unwrap_err().code().local_name().to_owned();
        assert_eq!(code(b"\xEF\xBB\xBF<?xml version='1.0' encoding='iso-8859-1'?><a/>"), "NMLT0003");
        assert!(decode(b"\xEF\xBB\xBF<?xml version='1.0' encoding='utf-8'?><a/>").is_ok());
        assert_eq!(code(b"<?xml version='1.0' encoding='UTF:8'?><a/>"), "NMLT0003");
        assert_eq!(code(b"<?xml version='1.0' encoding=' UTF-8'?><a/>"), "NMLT0003");
        assert_eq!(code(b"<?xml version='1.0' encoding='windows-1252'?><a>\x81</a>"), "NMLT0003");
        assert_eq!(code(b"<?xml version='1.0' encoding='UTF-16LE'?><a/>"), "NMLT0003");
        let japanese = b"<?xml version='1.0' encoding='Shift_JIS'?><a>\x93\xFA</a>";
        assert!(decode(japanese).unwrap().ends_with("<a>\u{65E5}</a>"));
        assert_eq!(code(b"<?xml version='1.0' encoding='Shift_JIS'?><a>\x93</a>"), "NMLT0003");
        assert!(decode(b"<a>\xFF</a>").is_err());
        assert!(decode(b"<?xml version='1.0' encoding='EBCDIC'?><a/>").is_err());
        // A processing instruction, and a long declaration.
        assert!(decode(b"<?xml-model encoding='EBCDIC'?><a/>").is_ok());
        let long = format!("<?xml version='1.0'{}encoding='ISO-8859-1'?><a>", " ".repeat(300));
        assert!(decode(&[long.as_bytes(), b"\xE4</a>"].concat()).unwrap().ends_with("\u{e4}</a>"));
    }

    #[test]
    fn line_endings_and_chars() {
        let first = |text: &str| prepare(text, None).map(|(text, _)| text);
        assert_eq!(first("a\r\nb\rc\r").unwrap(), "a\nb\nc\n");
        assert_eq!(first("a\r\u{85}b\u{2028}").unwrap(), "a\n\u{85}b\u{2028}");
        assert!(first("a\u{1}b").is_err());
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
            assert_eq!(String::from_utf8(text_as_bytes(text)).ok().as_deref(), Some(expected), "{text}");
        }
    }
}
