//! Encoding detection and input preparation (XML 1.0 §4.3.3, Appendix F,
//! §2.11 line-end handling).

use pegnix_xdm::chars::is_xml_char;
use pegnix_xdm::{Error, Location, PegnixCode, Result};

fn malformed(message: impl Into<String>) -> Error {
    Error::pegnix(PegnixCode::MalformedXml, message)
}

/// Decodes raw bytes to a string, honoring byte order marks and the
/// encoding declaration. The result does not contain the mark.
pub(crate) fn decode(bytes: &[u8]) -> Result<String> {
    let (text, names): (String, &[&str]) = match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => (utf8(rest)?, &["UTF-8", "UTF8"]),
        [0xFE, 0xFF, rest @ ..] => (utf16(rest, true)?, &["UTF-16", "UTF-16BE", "ISO-10646-UCS-2"]),
        [0xFF, 0xFE, rest @ ..] => (utf16(rest, false)?, &["UTF-16", "UTF-16LE", "ISO-10646-UCS-2"]),
        [0x00, 0x3C, 0x00, 0x3F, ..] => (utf16(bytes, true)?, &["UTF-16", "UTF-16BE", "ISO-10646-UCS-2"]),
        [0x3C, 0x00, 0x3F, 0x00, ..] => (utf16(bytes, false)?, &["UTF-16", "UTF-16LE", "ISO-10646-UCS-2"]),
        _ => return decode_declared(bytes),
    };
    // §4.3.3: another encoding than the declared one is a fatal error.
    match declared_encoding(text.as_bytes())? {
        Some(name) if !names.contains(&name.as_str()) => {
            Err(malformed(format!("the declared encoding '{name}' is not that of the document ({})", names[0])))
        }
        _ => Ok(text),
    }
}

/// Decodes an ASCII-compatible encoding.
fn decode_declared(bytes: &[u8]) -> Result<String> {
    match declared_encoding(bytes)?.as_deref() {
        None | Some("UTF-8" | "UTF8") => utf8(bytes),
        Some("ISO-8859-1" | "LATIN1" | "ISO_8859-1" | "L1") => Ok(bytes.iter().map(|&b| char::from(b)).collect()),
        Some("US-ASCII" | "ASCII") => {
            if let Some(i) = bytes.iter().position(|b| !b.is_ascii()) {
                return Err(malformed(format!("non-ASCII byte at offset {i} in a US-ASCII document")));
            }
            utf8(bytes)
        }
        Some("UTF-16") => Err(malformed("a UTF-16 document must start with a byte order mark")),
        Some(other) => Err(Error::unsupported(format!("unsupported encoding '{other}'"))),
    }
}

fn utf8(bytes: &[u8]) -> Result<String> {
    String::from_utf8(bytes.to_vec())
        .map_err(|e| malformed(format!("invalid UTF-8 at byte offset {}", e.utf8_error().valid_up_to())))
}

fn utf16(bytes: &[u8], big_endian: bool) -> Result<String> {
    if bytes.len() % 2 != 0 {
        return Err(malformed("truncated UTF-16 input"));
    }
    let units = bytes
        .chunks_exact(2)
        .map(|c| if big_endian { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) });
    char::decode_utf16(units).collect::<Result<String, _>>().map_err(|_| malformed("invalid UTF-16 surrogate sequence"))
}

/// Reads the encoding pseudo-attribute of an ASCII-compatible XML
/// declaration, upper-cased.
fn declared_encoding(bytes: &[u8]) -> Result<Option<String>> {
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
    let head = &bytes[..bytes.len().min(256)];
    if !head.starts_with(b"<?xml") {
        return None;
    }
    let end = head.windows(2).position(|w| w == b"?>")?;
    let decl = std::str::from_utf8(&head[..end]).ok()?;
    let after = &decl[decl.find("encoding")? + "encoding".len()..];
    let after = after.trim_start().strip_prefix('=')?.trim_start();
    let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let value = &after[1..];
    value.find(quote).map(|close| &value[..close])
}

/// Normalizes line endings (`\r\n` and `\r` become `\n`) and verifies that
/// every character is an XML `Char`.
pub(crate) fn prepare(text: &str) -> Result<String> {
    let mut line = 1;
    let mut column = 1;
    for c in text.chars() {
        if !is_xml_char(c) {
            return Err(
                malformed(format!("illegal character U+{:04X}", u32::from(c))).with_location(Location { line, column })
            );
        }
        if c == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    if text.contains('\r') { Ok(text.replace("\r\n", "\n").replace('\r', "\n")) } else { Ok(text.to_owned()) }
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
        // Only the first mark is one.
        assert_eq!(decode(b"\xFF\xFE\xFF\xFEa\x00").unwrap(), "\u{FEFF}a");
        let code = |bytes: &[u8]| decode(bytes).unwrap_err().code().local_name().to_owned();
        assert_eq!(code(b"\xEF\xBB\xBF<?xml version='1.0' encoding='iso-8859-1'?><a/>"), "PGNX0003");
        assert!(decode(b"\xEF\xBB\xBF<?xml version='1.0' encoding='utf-8'?><a/>").is_ok());
        assert_eq!(code(b"<?xml version='1.0' encoding='UTF:8'?><a/>"), "PGNX0003");
        assert_eq!(code(b"<?xml version='1.0' encoding=' UTF-8'?><a/>"), "PGNX0003");
        assert!(decode(b"<a>\xFF</a>").is_err());
        assert!(decode(b"<?xml version='1.0' encoding='EBCDIC'?><a/>").is_err());
    }

    #[test]
    fn line_endings_and_chars() {
        assert_eq!(prepare("a\r\nb\rc").unwrap(), "a\nb\nc");
        assert!(prepare("a\u{1}b").is_err());
    }
}
