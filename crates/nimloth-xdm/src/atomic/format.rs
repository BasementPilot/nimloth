//! Lexical and canonical forms of `xs:double` and `xs:float`.

/// Formats a double as required by F&O 3.1 §19.1.2.2 (casting `xs:double`
/// to `xs:string`).
///
/// Values with an absolute value in `[1e-6, 1e6)` use decimal notation
/// without an exponent; other values use the canonical exponential form
/// (`1.0E7`). Digits are the shortest representation that round-trips.
pub fn format_double(v: f64) -> String {
    if v.is_nan() {
        return "NaN".to_owned();
    }
    if v.is_infinite() {
        return if v > 0.0 { "INF" } else { "-INF" }.to_owned();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    let abs = v.abs();
    if (1e-6..1e6).contains(&abs) {
        // Rust's Display prints the shortest round-trip digits without an
        // exponent and without a trailing ".0" for integral values.
        format!("{v}")
    } else {
        exponential(&format!("{v:e}"))
    }
}

/// Formats a float (same rules as [`format_double`], using the shortest
/// digits that round-trip through `f32`).
pub fn format_float(v: f32) -> String {
    if v.is_nan() {
        return "NaN".to_owned();
    }
    if v.is_infinite() {
        return if v > 0.0 { "INF" } else { "-INF" }.to_owned();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    let abs = v.abs();
    if (1e-6..1e6).contains(&abs) { format!("{v}") } else { exponential(&format!("{v:e}")) }
}

/// Converts Rust's `1.5e-7` style into the XSD canonical `1.5E-7`,
/// ensuring at least one fractional digit (`1e7` becomes `1.0E7`).
fn exponential(rust: &str) -> String {
    match rust.split_once('e') {
        Some((mantissa, exponent)) => {
            if mantissa.contains('.') {
                format!("{mantissa}E{exponent}")
            } else {
                format!("{mantissa}.0E{exponent}")
            }
        }
        None => rust.to_owned(),
    }
}

/// Validates the XML Schema lexical form of `xs:double`/`xs:float`
/// (already whitespace-collapsed) and returns its value as `f64`.
///
/// Accepts `INF`, `+INF`, `-INF`, `NaN` and
/// `[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?`.
pub fn parse_double_lexical(s: &str) -> Option<f64> {
    match s {
        "INF" | "+INF" => return Some(f64::INFINITY),
        "-INF" => return Some(f64::NEG_INFINITY),
        "NaN" => return Some(f64::NAN),
        _ => {}
    }
    if let Some(value) = parse_short(s) {
        return Some(value);
    }
    if !is_numeric_lexical(s) {
        return None;
    }
    s.parse::<f64>().ok()
}

/// Numbers of up to 15 digits without exponent: the digits and the power of ten are exact as doubles,
/// so that the division gives the nearest double.
fn parse_short(s: &str) -> Option<f64> {
    let bytes = s.as_bytes();
    let (negative, bytes) = match bytes.split_first()? {
        (b'-', rest) => (true, rest),
        (b'+', rest) => (false, rest),
        _ => (false, bytes),
    };
    let (mut value, mut digits, mut point) = (0u64, 0usize, None);
    for b in bytes {
        match b {
            b'0'..=b'9' if digits < 15 => {
                value = value * 10 + u64::from(b - b'0');
                digits += 1;
            }
            b'.' if point.is_none() => point = Some(digits),
            _ => return None,
        }
    }
    if digits == 0 {
        return None;
    }
    let value = value as f64 / super::decimal::EXACT_POWERS.get(digits - point.unwrap_or(digits))?;
    Some(if negative { -value } else { value })
}

fn is_numeric_lexical(s: &str) -> bool {
    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if int_part.is_empty() && frac_part.is_empty() {
        return false;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit()) || !frac_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match exponent {
        None => true,
        Some(e) => {
            let digits = e.strip_prefix(['+', '-']).unwrap_or(e);
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_numbers_are_parsed_like_others() {
        for s in [
            "0",
            "-0",
            "+1",
            "1.",
            ".5",
            "-.5",
            "12.50",
            "0.1",
            "999999999999999",
            "0.000000000000001",
            "0.3",
            "1.005",
            "123456789.12345",
            "-273.15",
            "000.10",
            "4.35",
            "1234567890123456",
            "0.1234567890123456",
        ] {
            let expected = s.parse::<f64>().unwrap();
            assert_eq!(parse_double_lexical(s).map(f64::to_bits), Some(expected.to_bits()), "{s}");
            let decimal = crate::Decimal::parse(s).unwrap();
            let expected = decimal.to_string().parse::<f64>().unwrap();
            assert_eq!(decimal.to_f64().to_bits(), expected.to_bits(), "{s}");
        }
        for s in ["", "+", "-", ".", "1.2.3", "1-", " 1", "a"] {
            assert_eq!(parse_double_lexical(s), None, "{s}");
        }
        let mut seed = 7u64;
        for _ in 0..20_000 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let (digits, scale) = ((seed >> 20) % 10u64.pow((seed >> 12) as u32 % 18), (seed >> 8) as usize % 24);
            let text = format!("{digits:0>width$}", width = scale + 1);
            let (whole, fraction) = text.split_at(text.len() - scale);
            let text = format!("{whole}.{fraction}");
            let expected = text.parse::<f64>().unwrap().to_bits();
            assert_eq!(parse_double_lexical(&text).map(f64::to_bits), Some(expected), "{text}");
            assert_eq!(crate::Decimal::parse(&text).unwrap().to_f64().to_bits(), expected, "{text}");
        }
    }

    #[test]
    fn doubles() {
        assert_eq!(format_double(1.0), "1");
        assert_eq!(format_double(0.5), "0.5");
        assert_eq!(format_double(-0.0), "-0");
        assert_eq!(format_double(100000.0), "100000");
        assert_eq!(format_double(1000000.0), "1.0E6");
        assert_eq!(format_double(1.5e-7), "1.5E-7");
        assert_eq!(format_double(0.000001), "0.000001");
        assert_eq!(format_double(f64::NEG_INFINITY), "-INF");
        assert_eq!(format_double(1.0e300), "1.0E300");
        assert_eq!(format_double(0.1 + 0.2), "0.30000000000000004");
    }

    #[test]
    fn floats() {
        assert_eq!(format_float(0.1), "0.1");
        assert_eq!(format_float(1.0e7), "1.0E7");
    }

    #[test]
    fn lexical() {
        assert_eq!(parse_double_lexical("1e3"), Some(1000.0));
        assert_eq!(parse_double_lexical("-.5E-1"), Some(-0.05));
        assert_eq!(parse_double_lexical("+INF"), Some(f64::INFINITY));
        assert!(parse_double_lexical("NaN").unwrap().is_nan());
        assert_eq!(parse_double_lexical("inf"), None);
        assert_eq!(parse_double_lexical("infinity"), None);
        assert_eq!(parse_double_lexical("1e"), None);
        assert_eq!(parse_double_lexical("."), None);
        assert_eq!(parse_double_lexical(""), None);
        assert_eq!(parse_double_lexical("0x10"), None);
    }
}
