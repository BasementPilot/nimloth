//! Reading the text of a document in pieces: decoding, line ends and the check
//! of characters, as [`decode`](crate::decode) does it for a whole document.

use std::io::Read;

use nimloth_xdm::{Error, Location, Result, WorkBudget};

use crate::decode::{self, Version, malformed};
use crate::encodings::{complete_length, decode_legacy, decode_utf32};

/// How many bytes are read at once, at least.
const PIECE: usize = 1 << 16;
/// How far an XML declaration is looked for.
const MAX_DECLARATION: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Utf8,
    Utf16 {
        big_endian: bool,
    },
    Utf32 {
        big_endian: bool,
    },
    /// Another one, which the document declares.
    Legacy,
}

/// The text of a document that is read in pieces.
pub(crate) struct Feed {
    input: Box<dyn Read + Send>,
    /// How many bytes came from there.
    taken: u64,
    form: Form,
    /// The encodings that the document may declare, if its first bytes say what
    /// it is.
    names: &'static [&'static str],
    /// The encoding that the document declares, if that is needed to decode it.
    declared: String,
    /// Bytes that are not decoded yet, and how many were decoded.
    bytes: Vec<u8>,
    decoded: usize,
    /// Text that the next piece starts with.
    held: String,
    /// Known once the first piece was read.
    version: Option<Version>,
    at: Location,
    ended: bool,
}

impl Feed {
    pub fn new(input: Box<dyn Read + Send>) -> Result<Self> {
        let mut feed = Self {
            input,
            taken: 0,
            form: Form::Utf8,
            names: &[],
            declared: String::new(),
            bytes: Vec::new(),
            decoded: 0,
            held: String::new(),
            version: None,
            at: Location { line: 1, column: 1 },
            ended: false,
        };
        while feed.bytes.len() < 4 && !feed.ended {
            feed.read(PIECE)?;
        }
        feed.detect()?;
        Ok(feed)
    }

    /// Finds out about the encoding (XML 1.0 Appendix F).
    fn detect(&mut self) -> Result<()> {
        const UTF8: &[&str] = &["UTF-8", "UTF8"];
        const UTF16_BE: &[&str] = &["UTF-16", "UTF-16BE", "ISO-10646-UCS-2"];
        const UTF16_LE: &[&str] = &["UTF-16", "UTF-16LE", "ISO-10646-UCS-2"];
        let (form, mark, names): (Form, usize, &[&str]) = match self.bytes.as_slice() {
            [0x00, 0x00, 0xFE, 0xFF, ..] => (Form::Utf32 { big_endian: true }, 4, decode::UTF32_BE),
            [0xFF, 0xFE, 0x00, 0x00, ..] => (Form::Utf32 { big_endian: false }, 4, decode::UTF32_LE),
            [0x00, 0x00, 0x00, 0x3C, ..] => (Form::Utf32 { big_endian: true }, 0, decode::UTF32_BE),
            [0x3C, 0x00, 0x00, 0x00, ..] => (Form::Utf32 { big_endian: false }, 0, decode::UTF32_LE),
            [0xEF, 0xBB, 0xBF, ..] => (Form::Utf8, 3, UTF8),
            [0xFE, 0xFF, ..] => (Form::Utf16 { big_endian: true }, 2, UTF16_BE),
            [0xFF, 0xFE, ..] => (Form::Utf16 { big_endian: false }, 2, UTF16_LE),
            [0x00, 0x3C, 0x00, 0x3F, ..] => (Form::Utf16 { big_endian: true }, 0, UTF16_BE),
            [0x3C, 0x00, 0x3F, 0x00, ..] => (Form::Utf16 { big_endian: false }, 0, UTF16_LE),
            _ => {
                while self.bytes.starts_with(b"<?xml")
                    && !self.ended
                    && self.bytes.len() < MAX_DECLARATION
                    && !self.bytes.windows(2).any(|w| w == b"?>")
                {
                    self.read(PIECE)?;
                }
                let declared = decode::declared_encoding(&self.bytes)?;
                let form = match declared.as_deref() {
                    None | Some("UTF-8" | "UTF8") => Form::Utf8,
                    Some(name @ ("UTF-16" | "UTF-16BE" | "UTF-16LE" | "UTF-32" | "UTF-32BE" | "UTF-32LE")) => {
                        return Err(decode::not_declared(name));
                    }
                    Some(_) => Form::Legacy,
                };
                self.declared = declared.unwrap_or_default();
                (form, 0, &[])
            }
        };
        self.bytes.drain(..mark);
        self.form = form;
        self.names = names;
        Ok(())
    }

    fn read(&mut self, amount: usize) -> Result<()> {
        let wanted = self.bytes.len() + amount;
        let limit = amount as u64;
        let read = (&mut self.input).take(limit).read_to_end(&mut self.bytes);
        read.map_err(|e| Error::new("FODC0002", format!("the document cannot be read: {e}")))?;
        self.taken += (self.bytes.len() + amount - wanted) as u64;
        self.ended = self.bytes.len() < wanted;
        Ok(())
    }

    /// The same with another input, which goes on where this one is.
    pub fn resumed(&self, input: Box<dyn Read + Send>) -> Self {
        Self {
            input,
            taken: self.taken,
            form: self.form,
            names: self.names,
            declared: self.declared.clone(),
            bytes: self.bytes.clone(),
            decoded: self.decoded,
            held: self.held.clone(),
            version: self.version,
            at: self.at,
            ended: self.ended,
        }
    }

    /// How many bytes of the input were read.
    pub fn taken(&self) -> u64 {
        self.taken
    }

    /// The version of the document; only known after the first piece.
    pub fn version(&self) -> Version {
        self.version.unwrap_or(Version::V1_0)
    }

    /// Whether there is nothing more to come.
    pub fn at_end(&self) -> bool {
        self.ended && self.bytes.is_empty() && self.held.is_empty()
    }

    /// Adds the next piece, of `amount` bytes or more, to a text. The first one
    /// has all of the XML declaration.
    pub fn fill(&mut self, out: &mut String, amount: usize, budget: &WorkBudget) -> Result<()> {
        let mut piece = std::mem::take(&mut self.held);
        loop {
            if !self.ended {
                // Some encodings leave long parts for the next time, which are then looked at again.
                self.read(amount.max(PIECE).max(self.bytes.len()))?;
            }
            self.decode(&mut piece)?;
            let complete = self.version.is_some()
                || !piece.starts_with("<?xml")
                || piece.contains("?>")
                || piece.len() > MAX_DECLARATION;
            if complete || self.ended {
                break;
            }
        }
        budget.spend_text(piece.len())?;
        // A line end can go on in the next piece.
        if piece.ends_with('\r') && !self.ended {
            piece.pop();
            self.held.push('\r');
        }
        let first = self.version.is_none();
        let version = *self.version.get_or_insert_with(|| decode::declared_version(&piece));
        if first && !self.names.is_empty() {
            decode::check_declared(&piece, self.names)?;
        }
        let head = if first { decode::head_length(&piece, version) } else { 0 };
        if decode::verify(&piece, version, head, &mut self.at)? {
            decode::convert(&piece, version, out);
        } else {
            out.push_str(&piece);
        }
        Ok(())
    }

    /// Decodes what is complete.
    fn decode(&mut self, out: &mut String) -> Result<()> {
        let invalid = |offset: usize| malformed(format!("invalid UTF-8 at byte offset {offset}"));
        let used = match self.form {
            Form::Utf16 { big_endian } => {
                let mut used = self.bytes.len() / 2 * 2;
                let unit = |pair: &[u8]| match pair {
                    [a, b] if big_endian => u16::from_be_bytes([*a, *b]),
                    [a, b] => u16::from_le_bytes([*a, *b]),
                    _ => 0,
                };
                // The first half of a pair of surrogates waits for the second.
                let last = self.bytes.get(used.saturating_sub(2)..used).map_or(0, unit);
                if !self.ended && (0xD800..0xDC00).contains(&last) {
                    used -= 2;
                }
                if self.ended && used < self.bytes.len() {
                    return Err(malformed("invalid or truncated UTF-16 input"));
                }
                let units = self.bytes.get(..used).unwrap_or_default().chunks_exact(2).map(unit);
                for c in char::decode_utf16(units) {
                    out.push(c.map_err(|_| malformed("invalid or truncated UTF-16 input"))?);
                }
                used
            }
            Form::Utf32 { big_endian } => {
                let used = if self.ended { self.bytes.len() } else { self.bytes.len() / 4 * 4 };
                let invalid = |i: usize| malformed(format!("invalid UTF-32 at byte offset {}", self.decoded + i));
                let bytes = self.bytes.get(..used).unwrap_or_default();
                out.push_str(&decode_utf32(bytes, big_endian).map_err(invalid)?);
                used
            }
            Form::Legacy => {
                let name = &self.declared;
                let used = if self.ended { self.bytes.len() } else { complete_length(name, &self.bytes) };
                let invalid =
                    |i: usize| malformed(format!("the byte at offset {} is no character in {name}", self.decoded + i));
                let text = decode_legacy(name, self.bytes.get(..used).unwrap_or_default());
                let text = text.ok_or_else(|| Error::unsupported(format!("unsupported encoding '{name}'")))?;
                out.push_str(&text.map_err(invalid)?);
                used
            }
            Form::Utf8 => match std::str::from_utf8(&self.bytes) {
                Ok(text) => {
                    out.push_str(text);
                    text.len()
                }
                Err(e) if e.error_len().is_some() || self.ended => {
                    return Err(invalid(self.decoded + e.valid_up_to()));
                }
                Err(e) => {
                    let valid = self.bytes.get(..e.valid_up_to()).unwrap_or_default();
                    out.push_str(std::str::from_utf8(valid).map_err(|_| invalid(self.decoded))?);
                    valid.len()
                }
            },
        };
        self.bytes.drain(..used);
        self.decoded += used;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives a few bytes at a time.
    struct Slow(Vec<u8>, usize, usize);

    impl Read for Slow {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let rest = self.0.get(self.1..).unwrap_or_default();
            let count = rest.len().min(self.2).min(buffer.len());
            buffer[..count].copy_from_slice(&rest[..count]);
            self.1 += count;
            Ok(count)
        }
    }

    fn all(bytes: &[u8]) -> Result<String> {
        let budget = WorkBudget::unlimited();
        let mut feed = Feed::new(Box::new(Slow(bytes.to_vec(), 0, 3)))?;
        let mut out = String::new();
        while !feed.at_end() {
            feed.fill(&mut out, 1, &budget)?;
        }
        Ok(out)
    }

    fn declared(encoding: &str, content: &[u8]) -> Vec<u8> {
        let start = format!("<?xml version='1.0' encoding='{encoding}'?><a>");
        [start.as_bytes(), &content.repeat(50_000), b"</a>"].concat()
    }

    fn utf32(text: &str, bytes: fn(u32) -> [u8; 4]) -> Vec<u8> {
        text.chars().flat_map(|c| bytes(u32::from(c))).collect()
    }

    #[test]
    fn like_whole_documents() {
        let long = format!("<?xml version='1.0'?><a>{}</a>", "\u{e4}\r\n\u{1F600}\r".repeat(40_000));
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(long.encode_utf16().flat_map(u16::to_le_bytes));
        let mut big = vec![0xFE, 0xFF];
        big.extend(long.encode_utf16().flat_map(u16::to_be_bytes));
        let later = format!("<?xml version='1.1'?><a>{}</a>", "x\r\u{85}\u{2028}\r\r\n".repeat(30_000));
        let documents: Vec<Vec<u8>> = vec![
            long.clone().into_bytes(),
            utf16,
            big,
            later.into_bytes(),
            b"\xEF\xBB\xBF<a/>".to_vec(),
            b"<?xml version='1.0' encoding='ISO-8859-1'?><a>\xE4\r</a>\r".to_vec(),
            [b"<?xml version='1.0' encoding='cp1252'?><a>".as_slice(), &b"\x80\r\n".repeat(70_000), b"</a>"].concat(),
            b"<?xml version='1.0' encoding='Shift_JIS'?><a>\x82\xA0</a>".to_vec(),
            declared("Shift_JIS", b"\x82\xA0\x83\x5C\r\n"),
            declared("Shift_JIS", b"\x82\xA0"),
            declared("EUC-JP", b"\x8F\xB0\xA1\xA4\xA2 "),
            declared("ISO-2022-JP", b"\x1B$B$\"$$\x1B(B.\n\x1B(J\\\x1B(B<b/>"),
            declared("GB18030", b"\x81\x30\x81\x30\xB0\xA1-"),
            declared("Big5", b"\xA4\x40<b/>"),
            declared("EUC-KR", b"\xB0\xA1/"),
            utf32(&long, u32::to_be_bytes),
            utf32(&long, u32::to_le_bytes),
            utf32(&long.replace("<?xml version='1.0'?>", ""), u32::to_le_bytes),
            b"<a>\r".to_vec(),
            b"<".to_vec(),
            Vec::new(),
        ];
        for bytes in &documents {
            let expected = decode::prepare(&decode::decode(bytes).unwrap(), None).unwrap().0;
            assert_eq!(all(bytes).unwrap(), expected);
        }
    }

    #[test]
    fn errors() {
        let far = |end: &[u8]| [b"<a>\n".as_slice(), &b"x".repeat(100_000), end].concat();
        for bytes in [
            far(b"\xFF"),
            far(b"\xE4"),
            far(b"\n \x01"),
            b"\xFF\xFE<\x00a".to_vec(),
            b"\xFE\xFF\xD8\x00".to_vec(),
            b"\xEF\xBB\xBF<?xml version='1.0' encoding='iso-8859-1'?><a/>".to_vec(),
            b"<?xml version='1.0' encoding='UTF-16LE'?><a/>".to_vec(),
            [b"<?xml version='1.0' encoding='US-ASCII'?><a>".as_slice(), &b"x".repeat(100_000), b"\x80"].concat(),
            [declared("Shift_JIS", b"\x82\xA0"), b"\x82 ".to_vec()].concat(),
            [declared("ISO-2022-JP", b"a"), b"\x1B(B\x1B(B".to_vec()].concat(),
            [declared("GBK", b"\xB0\xA1-"), b"\xB0".to_vec()].concat(),
            [utf32(&"<a>".repeat(50_000), u32::to_be_bytes), vec![0]].concat(),
            [utf32(&"<a>".repeat(50_000), u32::to_be_bytes), vec![1; 4]].concat(),
            utf32("<?xml version='1.0' encoding='UTF-8'?><a/>", u32::to_le_bytes),
            b"<?xml version='1.0' encoding='UTF-32'?><a/>".to_vec(),
            declared("EBCDIC", b"x"),
        ] {
            let whole = decode::decode(&bytes).and_then(|t| decode::prepare(&t, None)).unwrap_err();
            let error = all(&bytes).unwrap_err();
            assert_eq!((error.message(), error.location()), (whole.message(), whole.location()));
        }
    }
}
