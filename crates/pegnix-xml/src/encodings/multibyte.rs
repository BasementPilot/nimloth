//! Encodings with several bytes for a character, as the Encoding Standard of
//! the WHATWG describes them (§10 to §13). What is not valid there is an
//! error here, not a replacement.

use std::sync::OnceLock;

use super::tables::{BIG5, EUC_KR, GB18030, GB18030_RANGES, Index, JIS0208, JIS0212};

/// An index as an array; U+FFFD stands for no character.
struct Table {
    index: &'static Index,
    characters: OnceLock<Vec<char>>,
}

impl Table {
    const fn new(index: &'static Index) -> Self {
        Self { index, characters: OnceLock::new() }
    }

    fn get(&self, number: usize) -> Option<char> {
        let characters = self.characters.get_or_init(|| {
            let mut all = Vec::new();
            for (start, run) in self.index {
                all.resize(usize::from(*start), char::REPLACEMENT_CHARACTER);
                all.extend(run.chars());
            }
            all
        });
        characters.get(number).copied().filter(|c| *c != char::REPLACEMENT_CHARACTER)
    }
}

static KANJI: Table = Table::new(JIS0208);
static MORE_KANJI: Table = Table::new(JIS0212);
static KOREAN: Table = Table::new(EUC_KR);
static CHINESE: Table = Table::new(GB18030);
static TRADITIONAL: Table = Table::new(BIG5);

/// Reads the character of a multi-byte sequence at the start of the bytes:
/// with its length, `None` if there is none.
type Sequence = fn(&[u8], &mut String) -> Option<usize>;

/// Decodes bytes, or gives the offset of an error. `None` if the encoding,
/// in capital letters and with hyphens, is none of these.
pub(super) fn decode(encoding: &str, bytes: &[u8]) -> Option<Result<String, usize>> {
    let sequence: Sequence = match encoding {
        "SHIFT-JIS" | "SJIS" | "X-SJIS" | "MS-KANJI" | "CSSHIFTJIS" | "WINDOWS-31J" | "MS932" => shift_jis,
        "EUC-JP" | "X-EUC-JP" | "CSEUCPKDFMTJAPANESE" => euc_jp,
        "ISO-2022-JP" | "CSISO2022JP" => return Some(iso_2022_jp(bytes)),
        "EUC-KR" | "CSEUCKR" | "KS-C-5601-1987" | "KS-C-5601-1989" | "KSC5601" | "KSC-5601" | "ISO-IR-149"
        | "KOREAN" | "WINDOWS-949" | "CSKSC56011987" => euc_kr,
        "GB18030" | "GBK" | "X-GBK" | "GB2312" | "GB-2312-80" | "CSGB2312" | "CSISO58GB231280" | "ISO-IR-58"
        | "CHINESE" => gb18030,
        "BIG5" | "BIG5-HKSCS" | "CN-BIG5" | "X-X-BIG5" | "CSBIG5" => big5,
        _ => return None,
    };
    let mut out = String::with_capacity(bytes.len());
    let mut offset = 0;
    while let Some(byte) = bytes.get(offset) {
        if byte.is_ascii() {
            out.push(char::from(*byte));
            offset += 1;
        } else {
            match sequence(&bytes[offset..], &mut out) {
                Some(length) => offset += length,
                None => return Some(Err(offset)),
            }
        }
    }
    Some(Ok(out))
}

/// See [`complete_length`](super::complete_length).
pub(super) fn complete_length(encoding: &str, bytes: &[u8]) -> usize {
    if !matches!(encoding, "ISO-2022-JP" | "CSISO2022JP") {
        // Such a byte is never the second one of a character or a later one.
        return bytes.iter().rposition(|b| *b < 0x30).map_or(0, |i| i + 1);
    }
    // After an ASCII character.
    let (mut offset, mut length, mut is_ascii) = (0, 0, true);
    while let Some(byte) = bytes.get(offset) {
        if *byte == 0x1B {
            let Some(escape) = bytes.get(offset + 1..offset + 3) else { break };
            is_ascii = escape == b"(B";
            offset += 3;
        } else {
            offset += 1;
            if is_ascii {
                length = offset;
            }
        }
    }
    length
}

/// The position of a byte within a range.
fn within(byte: u8, first: u8, last: u8) -> Option<usize> {
    (first..=last).contains(&byte).then(|| usize::from(byte - first))
}

/// The position of a trail byte within two ranges, the first up to 0x7E.
fn trail(byte: u8, first: u8, second: u8, last: u8) -> Option<usize> {
    within(byte, first, 0x7E).or_else(|| Some(within(byte, second, last)? + usize::from(0x7F - first)))
}

fn push(c: char, length: usize, out: &mut String) -> Option<usize> {
    out.push(c);
    Some(length)
}

/// A half-width character of JIS X 0201.
fn half_width(position: usize) -> Option<char> {
    char::from_u32(0xFF61 + u32::try_from(position).ok()?)
}

/// §12.3
fn shift_jis(bytes: &[u8], out: &mut String) -> Option<usize> {
    let lead = *bytes.first()?;
    if lead == 0x80 {
        return push('\u{80}', 1, out);
    }
    if let Some(position) = within(lead, 0xA1, 0xDF) {
        return push(half_width(position)?, 1, out);
    }
    let row = within(lead, 0x81, 0x9F).or_else(|| Some(within(lead, 0xE0, 0xFC)? + 0x1F))?;
    let number = row * 188 + trail(*bytes.get(1)?, 0x40, 0x80, 0xFC)?;
    let c = match number {
        // Characters of the user.
        8836..=10715 => char::from_u32(0xE000 + u32::try_from(number - 8836).ok()?)?,
        _ => KANJI.get(number)?,
    };
    push(c, 2, out)
}

/// §12.1
fn euc_jp(bytes: &[u8], out: &mut String) -> Option<usize> {
    let (lead, next) = (*bytes.first()?, *bytes.get(1)?);
    if lead == 0x8E {
        return push(half_width(within(next, 0xA1, 0xDF)?)?, 2, out);
    }
    let pair = |row, cell| Some(within(row, 0xA1, 0xFE)? * 94 + within(cell, 0xA1, 0xFE)?);
    if lead == 0x8F {
        return push(MORE_KANJI.get(pair(next, *bytes.get(2)?)?)?, 3, out);
    }
    push(KANJI.get(pair(lead, next)?)?, 2, out)
}

/// §12.2: escape sequences switch between character sets.
fn iso_2022_jp(bytes: &[u8]) -> Result<String, usize> {
    #[derive(Clone, Copy)]
    enum Set {
        Ascii,
        Roman,
        Katakana,
        Kanji,
    }
    let mut out = String::with_capacity(bytes.len());
    let mut set = Set::Ascii;
    let mut offset = 0;
    // Whether an escape sequence came last: there must be characters between.
    let mut escaped = false;
    while let Some(byte) = bytes.get(offset) {
        if *byte == 0x1B {
            set = match bytes.get(offset + 1..offset + 3) {
                Some(b"(B") if !escaped => Set::Ascii,
                Some(b"(J") if !escaped => Set::Roman,
                Some(b"(I") if !escaped => Set::Katakana,
                Some(b"$@" | b"$B") if !escaped => Set::Kanji,
                _ => return Err(offset),
            };
            escaped = true;
            offset += 3;
            continue;
        }
        let (c, length) = match set {
            Set::Ascii | Set::Roman if !byte.is_ascii() || matches!(byte, 0x0E | 0x0F) => (None, 1),
            Set::Roman if *byte == 0x5C => (Some('\u{A5}'), 1),
            Set::Roman if *byte == 0x7E => (Some('\u{203E}'), 1),
            Set::Ascii | Set::Roman => (Some(char::from(*byte)), 1),
            Set::Katakana => (within(*byte, 0x21, 0x5F).and_then(half_width), 1),
            Set::Kanji => {
                let cell = bytes.get(offset + 1).and_then(|b| within(*b, 0x21, 0x7E));
                let number = within(*byte, 0x21, 0x7E).zip(cell).map(|(row, cell)| row * 94 + cell);
                (number.and_then(|n| KANJI.get(n)), 2)
            }
        };
        out.push(c.ok_or(offset)?);
        escaped = false;
        offset += length;
    }
    Ok(out)
}

/// §13.1
fn euc_kr(bytes: &[u8], out: &mut String) -> Option<usize> {
    let number = within(*bytes.first()?, 0x81, 0xFE)? * 190 + within(*bytes.get(1)?, 0x41, 0xFE)?;
    push(KOREAN.get(number)?, 2, out)
}

/// §11.1
fn big5(bytes: &[u8], out: &mut String) -> Option<usize> {
    let number = within(*bytes.first()?, 0x81, 0xFE)? * 157 + trail(*bytes.get(1)?, 0x40, 0xA1, 0xFE)?;
    // These have two code points.
    match number {
        1133 => out.push_str("\u{CA}\u{304}"),
        1135 => out.push_str("\u{CA}\u{30C}"),
        1164 => out.push_str("\u{EA}\u{304}"),
        1166 => out.push_str("\u{EA}\u{30C}"),
        _ => out.push(TRADITIONAL.get(number)?),
    }
    Some(2)
}

/// §10.2, also for GBK, which is a part of it.
fn gb18030(bytes: &[u8], out: &mut String) -> Option<usize> {
    let lead = *bytes.first()?;
    if lead == 0x80 {
        return push('\u{20AC}', 1, out);
    }
    let row = within(lead, 0x81, 0xFE)?;
    let second = *bytes.get(1)?;
    let Some(digit) = within(second, b'0', b'9') else {
        return push(CHINESE.get(row * 190 + trail(second, 0x40, 0x80, 0xFE)?)?, 2, out);
    };
    let (third, fourth) = (within(*bytes.get(2)?, 0x81, 0xFE)?, within(*bytes.get(3)?, b'0', b'9')?);
    let number = u32::try_from(((row * 10 + digit) * 126 + third) * 10 + fourth).ok()?;
    let code = match number {
        7457 => 0xE7C7,
        39420..=188_999 | 1_237_576.. => return None,
        _ => {
            let after = GB18030_RANGES.partition_point(|(start, _)| *start <= number);
            let (start, code) = GB18030_RANGES.get(after.checked_sub(1)?)?;
            code + (number - start)
        }
    };
    push(char::from_u32(code)?, 4, out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[track_caller]
    fn check(encoding: &str, bytes: &[u8], expected: Result<&str, usize>) {
        assert_eq!(decode(encoding, bytes).unwrap(), expected.map(str::to_owned), "{encoding} {bytes:X?}");
    }

    #[test]
    fn japanese() {
        check("SHIFT-JIS", b"a\\\x93\xFA\x96\x7B\xB1\x80", Ok("a\\日本\u{FF71}\u{80}"));
        check("WINDOWS-31J", b"\x87\x40\xF0\x40\xF9\xFC", Ok("\u{2460}\u{E000}\u{E757}"));
        for bad in [&b"a\xA0"[..], b"a\x93", b"a\x93\x7F", b"a\x93\xFD", b"a\xFD\x40", b"a\x85\x40"] {
            check("SHIFT-JIS", bad, Err(1));
        }
        check("EUC-JP", b"a\xC6\xFC\xCB\xDC\x8E\xB1\x8F\xB0\xA1", Ok("a日本\u{FF71}丂"));
        for bad in [&b"a\x80"[..], b"a\xC6", b"a\xC6a", b"a\x8E\xE0", b"a\x8F\xB0", b"a\x8F\xA1\xA1", b"a\xFF\xA1"] {
            check("EUC-JP", bad, Err(1));
        }
        check("ISO-2022-JP", b"a\x1B$BF|K\\\x1B(J\\~a\x1B(I1\x1B(Ba", Ok("a日本\u{A5}\u{203E}a\u{FF71}a"));
        check("ISO-2022-JP", b"\x1B$@F|\x1B(B", Ok("日"));
        for bad in [&b"a\x80"[..], b"a\x0E", b"a\x1B", b"a\x1B$", b"a\x1B$A", b"a\x1B$B"] {
            let expected = if bad.ends_with(b"$B") { Ok("a") } else { Err(1) };
            check("ISO-2022-JP", bad, expected);
        }
        check("ISO-2022-JP", b"\x1B$BF", Err(3));
        check("ISO-2022-JP", b"\x1B$BF\n", Err(3));
        check("ISO-2022-JP", b"\x1B(I`", Err(3));
        check("ISO-2022-JP", b"\x1B$B\x1B(B", Err(3));
    }

    #[test]
    fn korean_and_chinese() {
        check("EUC-KR", b"a\xB0\xA1\x81\x41", Ok("a가갂"));
        for bad in [&b"a\x80"[..], b"a\xB0", b"a\xB0\x40", b"a\xFF\xA1", b"a\xC9\xA1"] {
            check("EUC-KR", bad, Err(1));
        }
        check("BIG5", b"a\xA4\xA4\xA4\xE5\xA1\x40", Ok("a中文\u{3000}"));
        check(
            "BIG5-HKSCS",
            b"\x88\x62\x88\x64\x88\xA3\x88\xA5",
            Ok("\u{CA}\u{304}\u{CA}\u{30C}\u{EA}\u{304}\u{EA}\u{30C}"),
        );
        for bad in [&b"a\x80"[..], b"a\xA4", b"a\xA4\x7F", b"a\xA4\xA0", b"a\x81\x40"] {
            check("BIG5", bad, Err(1));
        }
        check("GB2312", b"a\xD6\xD0\xCE\xC4\x80", Ok("a中文\u{20AC}"));
        check("GB18030", b"\x81\x30\x81\x30\x84\x31\xA4\x39\x90\x30\x81\x30\xE3\x32\x9A\x35", {
            Ok("\u{80}\u{FFFF}\u{10000}\u{10FFFF}")
        });
        check("GB18030", b"\x81\x35\xF4\x37\x81\x39\xEE\x39", Ok("\u{E7C7}\u{3400}"));
        for bad in [
            &b"a\xFF"[..],
            b"a\xD6",
            b"a\xD6\x7F",
            b"a\x81\x30\x81",
            b"a\x81\x30\x81a",
            b"a\x81\x30\x7F\x30",
            b"a\x84\x31\xA5\x30",
            b"a\xE3\x32\x9A\x36",
        ] {
            check("GB18030", bad, Err(1));
        }
        assert!(decode("EBCDIC", b"").is_none());
    }
}
