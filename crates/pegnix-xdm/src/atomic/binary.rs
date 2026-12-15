//! `xs:hexBinary` and `xs:base64Binary` lexical forms (XSD 1.1 §3.3.15–16).

use crate::chars::collapse_whitespace;

/// Decodes the `xs:hexBinary` lexical form (after whitespace collapsing).
pub(crate) fn parse_hex(s: &str) -> Option<Vec<u8>> {
    let s = collapse_whitespace(s);
    if s.len() % 2 != 0 {
        return None;
    }
    let digit = |b: u8| (b as char).to_digit(16);
    s.as_bytes().chunks(2).map(|pair| Some((digit(pair[0])? * 16 + digit(pair[1])?) as u8)).collect()
}

/// The canonical (upper-case) hexBinary representation.
pub(crate) fn format_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn value(c: u8) -> Option<u8> {
    ALPHABET.iter().position(|&a| a == c).map(|p| p as u8)
}

/// Decodes the `xs:base64Binary` lexical form. Single spaces may separate
/// characters; padding must follow the XSD rules (the bits discarded by
/// padding must be zero).
pub(crate) fn parse_base64(s: &str) -> Option<Vec<u8>> {
    let collapsed = collapse_whitespace(s);
    let chars: Vec<u8> = collapsed.bytes().filter(|&b| b != b' ').collect();
    if chars.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(chars.len() / 4 * 3);
    let quads = chars.len() / 4;
    for (i, quad) in chars.chunks(4).enumerate() {
        let last = i + 1 == quads;
        let pad = quad.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n: u32 = 0;
        for &c in &quad[..4 - pad] {
            n = (n << 6) | u32::from(value(c)?);
        }
        match pad {
            0 => out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]),
            1 => {
                // 18 bits: the low 2 bits must be zero.
                if n & 0b11 != 0 {
                    return None;
                }
                out.extend_from_slice(&[(n >> 10) as u8, (n >> 2) as u8]);
            }
            _ => {
                // 12 bits: the low 4 bits must be zero.
                if n & 0b1111 != 0 {
                    return None;
                }
                out.push((n >> 4) as u8);
            }
        }
    }
    Some(out)
}

/// The canonical base64Binary representation (no whitespace).
pub(crate) fn format_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        let symbols = [(n >> 18) & 63, (n >> 12) & 63, (n >> 6) & 63, n & 63];
        for (i, s) in symbols.iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[*s as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex() {
        assert_eq!(parse_hex("0fA1"), Some(vec![0x0f, 0xa1]));
        assert_eq!(parse_hex(""), Some(vec![]));
        assert_eq!(parse_hex("abc"), None);
        assert_eq!(parse_hex("zz"), None);
        assert_eq!(format_hex(&[0x0f, 0xa1]), "0FA1");
    }

    #[test]
    fn base64() {
        for (text, bytes) in [("", &b""[..]), ("Zg==", b"f"), ("Zm8=", b"fo"), ("Zm9v", b"foo"), ("Zm9vYg==", b"foob")]
        {
            assert_eq!(parse_base64(text).as_deref(), Some(bytes));
            assert_eq!(format_base64(bytes), text);
        }
        assert_eq!(parse_base64("Zm9 vYg =="), Some(b"foob".to_vec()));
        assert_eq!(parse_base64("AQI"), None);
        assert_eq!(parse_base64("Zh=="), None);
        assert_eq!(parse_base64("Zg==Zg=="), None);
        assert_eq!(parse_base64("Z==="), None);
    }
}
