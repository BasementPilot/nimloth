//! `fn:format-number` and decimal formats (F&O 3.1 §4.7).

use std::cell::RefCell;
use std::rc::Rc;

use nimloth_xdm::{AtomicValue, Error, Result};

use super::numbering::{digit_zero, picture_error};

/// A decimal format: the characters and strings used by `fn:format-number`
/// (F&O 3.1 §4.7.1). The default values are those of the unnamed default
/// decimal format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecimalFormat {
    /// `decimal-separator` (default `.`).
    pub decimal_separator: char,
    /// `grouping-separator` (default `,`).
    pub grouping_separator: char,
    /// `exponent-separator` (default `e`).
    pub exponent_separator: char,
    /// `infinity` (default `Infinity`).
    pub infinity: String,
    /// `minus-sign` (default `-`).
    pub minus_sign: char,
    /// `NaN` (default `NaN`).
    pub nan: String,
    /// `percent` (default `%`).
    pub percent: char,
    /// `per-mille` (default `‰`).
    pub per_mille: char,
    /// `zero-digit` (default `0`): the zero of the decimal digit family.
    pub zero_digit: char,
    /// `digit` (default `#`): the optional digit sign.
    pub digit: char,
    /// `pattern-separator` (default `;`).
    pub pattern_separator: char,
}

impl Default for DecimalFormat {
    fn default() -> Self {
        Self {
            decimal_separator: '.',
            grouping_separator: ',',
            exponent_separator: 'e',
            infinity: "Infinity".to_owned(),
            minus_sign: '-',
            nan: "NaN".to_owned(),
            percent: '%',
            per_mille: '\u{2030}',
            zero_digit: '0',
            digit: '#',
            pattern_separator: ';',
        }
    }
}

impl DecimalFormat {
    /// The default one.
    pub fn standard() -> &'static DecimalFormat {
        static STANDARD: std::sync::LazyLock<DecimalFormat> = std::sync::LazyLock::new(DecimalFormat::default);
        &STANDARD
    }

    /// Sets a property by its name as used in XSLT, XQuery and QT3
    /// (`decimal-separator`, `grouping-separator`, ...). Single-character
    /// properties must have a one-character value; `zero-digit` must be a
    /// digit with value zero.
    pub fn set_property(&mut self, name: &str, value: &str) -> Result<()> {
        let single = || {
            let mut chars = value.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Ok(c),
                _ => Err(Error::new("XPST0003", format!("decimal format property {name} must be a single character"))),
            }
        };
        match name {
            "decimal-separator" => self.decimal_separator = single()?,
            "grouping-separator" => self.grouping_separator = single()?,
            "exponent-separator" => self.exponent_separator = single()?,
            "minus-sign" => self.minus_sign = single()?,
            "percent" => self.percent = single()?,
            "per-mille" => self.per_mille = single()?,
            "digit" => self.digit = single()?,
            "pattern-separator" => self.pattern_separator = single()?,
            "zero-digit" => {
                let c = single()?;
                if digit_zero(c) != Some(c) {
                    return Err(Error::new("XPST0003", format!("'{c}' is not a zero digit")));
                }
                self.zero_digit = c;
            }
            "infinity" => self.infinity = value.to_owned(),
            "NaN" => self.nan = value.to_owned(),
            other => return Err(Error::new("XPST0003", format!("unknown decimal format property '{other}'"))),
        }
        Ok(())
    }

    /// Checks that the characters with a meaning in pictures differ, and that the zero digit is one.
    pub fn check(&self) -> Result<()> {
        if digit_zero(self.zero_digit) != Some(self.zero_digit) {
            return Err(Error::new("XPST0003", format!("'{}' is not a zero digit", self.zero_digit)));
        }
        let characters = [
            self.decimal_separator,
            self.grouping_separator,
            self.exponent_separator,
            self.percent,
            self.per_mille,
            self.digit,
            self.pattern_separator,
        ];
        for (i, c) in characters.iter().enumerate() {
            if self.digit_value(*c).is_some() || characters.iter().skip(i + 1).any(|other| other == c) {
                return Err(Error::new("XPST0003", format!("'{c}' has several meanings in the decimal format")));
            }
        }
        Ok(())
    }

    fn digit_value(&self, c: char) -> Option<u32> {
        let d = u32::from(c).checked_sub(u32::from(self.zero_digit))?;
        (d < 10).then_some(d)
    }

    fn is_active(&self, c: char) -> bool {
        self.digit_value(c).is_some() || c == self.digit || c == self.decimal_separator || c == self.grouping_separator
    }
}

/// The analysed form of one sub-picture (§4.7.4).
#[derive(Debug, Default)]
struct SubPicture {
    prefix: String,
    suffix: String,
    integer_grouping: Vec<usize>,
    integer_digit_positions: usize,
    min_integer: usize,
    scaling: usize,
    fraction_grouping: Vec<usize>,
    min_fraction: usize,
    max_fraction: usize,
    exponent: Option<usize>,
    percent: bool,
    per_mille: bool,
}

/// The sub-pictures for positive and for negative numbers.
type Pictures = (SubPicture, Option<SubPicture>);

thread_local! {
    /// The last picture, as programs often use the same one again and again.
    #[allow(clippy::missing_const_for_thread_local, reason = "it is const")]
    static LAST: RefCell<Option<(String, DecimalFormat, Rc<Pictures>)>> = const { RefCell::new(None) };
}

fn pictures(picture: &str, df: &DecimalFormat) -> Result<Rc<Pictures>> {
    let known = LAST.with_borrow(|last| {
        last.as_ref().filter(|(text, format, _)| text == picture && format == df).map(|(_, _, known)| Rc::clone(known))
    });
    if let Some(known) = known {
        return Ok(known);
    }
    let chars: Vec<char> = picture.chars().collect();
    let parts: Vec<&[char]> = chars.split(|c| *c == df.pattern_separator).collect();
    if parts.len() > 2 {
        return Err(picture_error(format!("picture '{picture}' has more than two sub-pictures")));
    }
    let positive = analyse(parts[0], df)?;
    let negative = parts.get(1).map(|p| analyse(p, df)).transpose()?;
    let pictures = Rc::new((positive, negative));
    if picture.len() <= 256 {
        LAST.set(Some((picture.to_owned(), df.clone(), Rc::clone(&pictures))));
    }
    Ok(pictures)
}

fn analyse(picture: &[char], df: &DecimalFormat) -> Result<SubPicture> {
    let err = |m: &str| picture_error(format!("invalid picture '{}': {m}", picture.iter().collect::<String>()));
    let active: Vec<bool> = picture.iter().map(|c| df.is_active(*c)).collect();
    // An exponent separator is one only between two active characters.
    let mut exponent_at = None;
    let first_active = active.iter().position(|a| *a);
    let last_active = active.iter().rposition(|a| *a);
    for (i, c) in picture.iter().enumerate() {
        if *c == df.exponent_separator
            && !active[i]
            && first_active.is_some_and(|first| first < i)
            && last_active.is_some_and(|last| last > i)
        {
            if exponent_at.is_some() {
                return Err(err("more than one exponent separator"));
            }
            exponent_at = Some(i);
        }
    }
    let is_active = |i: usize| active[i] || exponent_at == Some(i);
    let first = (0..picture.len()).find(|i| is_active(*i)).ok_or_else(|| err("no digit or optional digit sign"))?;
    let last = (0..picture.len()).rev().find(|i| is_active(*i)).unwrap_or(first);
    if (first..=last).any(|i| !is_active(i)) {
        return Err(err("a passive character between active characters"));
    }
    let mut sp = SubPicture {
        prefix: picture[..first].iter().collect(),
        suffix: picture[last + 1..].iter().collect(),
        ..SubPicture::default()
    };
    let percents = picture.iter().filter(|c| **c == df.percent).count();
    let per_milles = picture.iter().filter(|c| **c == df.per_mille).count();
    if percents + per_milles > 1 {
        return Err(err("more than one percent or per-mille sign"));
    }
    sp.percent = percents == 1;
    sp.per_mille = per_milles == 1;
    let (mantissa, exponent) = match exponent_at {
        Some(e) => (&picture[first..e], Some(&picture[e + 1..=last])),
        None => (&picture[first..=last], None),
    };
    if let Some(exp) = exponent {
        if sp.percent || sp.per_mille {
            return Err(err("an exponent with a percent or per-mille sign"));
        }
        if exp.is_empty() || exp.iter().any(|c| df.digit_value(*c).is_none()) {
            return Err(err("the exponent must consist of digits"));
        }
        sp.exponent = Some(exp.len());
    }
    if !mantissa.iter().any(|c| df.digit_value(*c).is_some() || *c == df.digit) {
        return Err(err("no digit or optional digit sign"));
    }
    let separators = mantissa.iter().filter(|c| **c == df.decimal_separator).count();
    if separators > 1 {
        return Err(err("more than one decimal separator"));
    }
    let point = mantissa.iter().position(|c| *c == df.decimal_separator);
    let (integer, fraction) = match point {
        Some(p) => (&mantissa[..p], &mantissa[p + 1..]),
        None => (mantissa, &mantissa[mantissa.len()..]),
    };
    let g = df.grouping_separator;
    for w in mantissa.windows(2) {
        if w[0] == g && w[1] == g {
            return Err(err("adjacent grouping separators"));
        }
        if (w[0] == g && w[1] == df.decimal_separator) || (w[0] == df.decimal_separator && w[1] == g) {
            return Err(err("a grouping separator next to the decimal separator"));
        }
    }
    if point.is_none() && integer.last() == Some(&g) {
        return Err(err("a grouping separator at the end of the integer part"));
    }
    // Integer part: no optional digit after a mandatory digit.
    let mut seen_digit = false;
    for c in integer {
        if df.digit_value(*c).is_some() {
            seen_digit = true;
        } else if *c == df.digit && seen_digit {
            return Err(err("an optional digit sign after a digit in the integer part"));
        }
    }
    // Fractional part: no mandatory digit after an optional digit.
    let mut seen_optional = false;
    for c in fraction {
        if *c == df.digit {
            seen_optional = true;
        } else if df.digit_value(*c).is_some() && seen_optional {
            return Err(err("a digit after an optional digit sign in the fractional part"));
        }
    }
    let is_digit = |c: &char| df.digit_value(*c).is_some() || *c == df.digit;
    let mut behind = 0;
    for c in integer.iter().rev() {
        if *c == g {
            sp.integer_grouping.push(behind);
        } else if is_digit(c) {
            behind += 1;
        }
    }
    sp.integer_digit_positions = behind;
    sp.min_integer = integer.iter().filter(|c| df.digit_value(**c).is_some()).count();
    sp.scaling = sp.min_integer;
    let mut before = 0;
    for c in fraction {
        if *c == g {
            sp.fraction_grouping.push(before);
        } else if is_digit(c) {
            before += 1;
        }
    }
    sp.min_fraction = fraction.iter().filter(|c| df.digit_value(**c).is_some()).count();
    sp.max_fraction = fraction.iter().filter(|c| is_digit(c)).count();
    if sp.min_integer == 0 && sp.max_fraction == 0 {
        if sp.exponent.is_some() {
            sp.min_fraction = 1;
            sp.max_fraction = 1;
        } else {
            sp.min_integer = 1;
        }
    }
    if sp.exponent.is_some() && sp.min_integer == 0 && integer.contains(&df.digit) {
        sp.min_integer = 1;
    }
    if sp.min_integer == 0 && sp.min_fraction == 0 {
        sp.min_fraction = 1;
    }
    Ok(sp)
}

/// A finite non-negative decimal number `0.d1d2... × 10^point`, without
/// trailing zeros; zero has no digits.
#[derive(Clone, Debug)]
struct Digits {
    digits: Vec<u8>,
    point: i64,
}

impl Digits {
    /// From a plain or scientific decimal string such as `123.45` or
    /// `1.5e-7` (sign already removed).
    fn parse(s: &str) -> Option<Digits> {
        let (mantissa, exp) = match s.split_once(['e', 'E']) {
            Some((m, e)) => (m, e.parse::<i64>().ok()?),
            None => (s, 0),
        };
        let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let mut digits: Vec<u8> = int.bytes().chain(frac.bytes()).map(|b| b.wrapping_sub(b'0')).collect();
        if digits.iter().any(|d| *d > 9) {
            return None;
        }
        let mut point = int.len() as i64 + exp;
        let leading = digits.iter().take_while(|d| **d == 0).count();
        digits.drain(..leading);
        point -= leading as i64;
        while digits.last() == Some(&0) {
            digits.pop();
        }
        if digits.is_empty() {
            point = 0;
        }
        Some(Digits { digits, point })
    }

    fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }

    /// Rounds half-to-even to `places` digits after the decimal point.
    fn round(&mut self, places: i64) {
        let keep = self.point + places;
        if keep >= self.digits.len() as i64 {
            return;
        }
        if keep < 0 {
            self.digits.clear();
            self.point = 0;
            return;
        }
        let keep = keep as usize;
        let first_dropped = self.digits[keep];
        let rest_nonzero = self.digits[keep + 1..].iter().any(|d| *d != 0);
        let last_kept_odd = keep > 0 && self.digits[keep - 1] % 2 == 1;
        let up = first_dropped > 5 || (first_dropped == 5 && (rest_nonzero || last_kept_odd));
        self.digits.truncate(keep);
        if up {
            let mut i = keep;
            loop {
                if i == 0 {
                    self.digits.insert(0, 1);
                    self.point += 1;
                    break;
                }
                i -= 1;
                if self.digits[i] == 9 {
                    self.digits[i] = 0;
                } else {
                    self.digits[i] += 1;
                    break;
                }
            }
        }
        while self.digits.last() == Some(&0) {
            self.digits.pop();
        }
        if self.digits.is_empty() {
            self.point = 0;
        }
    }

    /// The digits before the decimal point (empty for values below one).
    fn integer_digits(&self) -> Vec<u8> {
        if self.point <= 0 {
            return Vec::new();
        }
        let p = self.point as usize;
        let mut out: Vec<u8> = self.digits.iter().take(p).copied().collect();
        out.resize(p, 0);
        out
    }

    /// The digits after the decimal point, without trailing zeros.
    fn fraction_digits(&self) -> Vec<u8> {
        let mut out = Vec::new();
        if self.point < 0 {
            out.resize((-self.point) as usize, 0);
        }
        let skip = self.point.max(0) as usize;
        out.extend(self.digits.iter().skip(skip));
        out
    }
}

/// The sign and magnitude of a numeric value, or `None` for NaN and
/// `Some((negative, None))` for infinities.
fn decompose(value: &AtomicValue) -> Option<(bool, Option<Digits>)> {
    let (negative, text) = match value {
        AtomicValue::Double(d) => {
            if d.is_nan() {
                return None;
            }
            if d.is_infinite() {
                return Some((*d < 0.0, None));
            }
            (d.is_sign_negative(), format!("{:e}", d.abs()))
        }
        AtomicValue::Float(f) => {
            if f.is_nan() {
                return None;
            }
            if f.is_infinite() {
                return Some((*f < 0.0, None));
            }
            (f.is_sign_negative(), format!("{:e}", f.abs()))
        }
        other => {
            let s = other.string_value();
            match s.strip_prefix('-') {
                Some(rest) => (true, rest.to_owned()),
                None => (false, s),
            }
        }
    };
    Some((negative, Digits::parse(&text)))
}

fn insert_grouping(digits: &[char], positions: &[usize], capacity: usize, separator: char) -> String {
    if positions.is_empty() {
        return digits.iter().collect();
    }
    let positions: std::collections::HashSet<usize> = positions.iter().copied().collect();
    // Regular grouping: every multiple of the smallest position that lies
    // within the integer part of the picture holds a separator.
    let regular = positions.iter().copied().filter(|p| *p > 0).min().filter(|g| {
        positions.iter().all(|p| p % g == 0)
            && (1..).map(|k| k * g).take_while(|p| *p < capacity).all(|p| positions.contains(&p))
    });
    let n = digits.len();
    let mut out = String::new();
    for (i, c) in digits.iter().enumerate() {
        let from_right = n - i;
        if i > 0 {
            let here = match regular {
                Some(g) => from_right % g == 0,
                None => positions.contains(&from_right),
            };
            if here {
                out.push(separator);
            }
        }
        out.push(*c);
    }
    out
}

/// Formats `value` with `picture` (§4.7.5). `None` stands for an empty
/// argument (formatted as NaN).
pub(crate) fn format_number(value: Option<&AtomicValue>, picture: &str, df: &DecimalFormat) -> Result<String> {
    let pictures = pictures(picture, df)?;
    let (positive, negative) = &*pictures;
    let Some((is_negative, magnitude)) = value.and_then(decompose) else {
        return Ok(df.nan.clone());
    };
    // The sign selects the sub-picture; only that sub-picture's percent or
    // per-mille sign scales the value (§4.7.5 steps 2 and 3).
    let sp = match (negative, is_negative) {
        (Some(n), true) => n,
        _ => positive,
    };
    let multiplier = match (sp.percent, sp.per_mille) {
        (true, _) => 100.0,
        (_, true) => 1000.0,
        _ => 1.0,
    };
    // Scaling happens in the value's own type, so a double can overflow to
    // infinity.
    let binary = matches!(value, Some(AtomicValue::Double(_) | AtomicValue::Float(_)));
    let scaled = match value.filter(|_| multiplier != 1.0) {
        Some(AtomicValue::Double(d)) => Some(AtomicValue::Double(d * multiplier)),
        Some(AtomicValue::Float(f)) => Some(AtomicValue::Float(f * multiplier as f32)),
        _ => None,
    };
    let magnitude = match &scaled {
        None => magnitude,
        Some(scaled) => match decompose(scaled) {
            Some((_, magnitude)) => magnitude,
            None => return Ok(df.nan.clone()),
        },
    };
    let (prefix, suffix) = if is_negative && negative.is_none() {
        (format!("{}{}", df.minus_sign, sp.prefix), sp.suffix.clone())
    } else {
        (sp.prefix.clone(), sp.suffix.clone())
    };
    let Some(mut digits) = magnitude else {
        return Ok(format!("{prefix}{}{suffix}", df.infinity));
    };
    if !binary {
        if sp.percent {
            digits.point += 2;
        } else if sp.per_mille {
            digits.point += 3;
        }
    }
    if digits.is_zero() {
        digits.point = 0;
    }
    let mut exponent = 0i64;
    if sp.exponent.is_some() && !digits.is_zero() {
        // Choose the exponent so that the mantissa has `scaling` integer
        // digits (or is below one when the scaling factor is zero).
        // The exponent is chosen before rounding: 0.99999999 with `0.0e0`
        // gives `10.0e-1`.
        let scale = sp.scaling as i64;
        exponent = digits.point - scale;
        digits.point = scale;
        digits.round(sp.max_fraction as i64);
    } else {
        digits.round(sp.max_fraction as i64);
    }
    let zero = u32::from(df.zero_digit);
    let map = |d: &u8| char::from_u32(zero + u32::from(*d)).unwrap_or('0');
    let mut integer: Vec<char> = digits.integer_digits().iter().map(map).collect();
    if integer.len() < sp.min_integer {
        integer.splice(0..0, vec![df.zero_digit; sp.min_integer - integer.len()]);
    }
    let mut fraction: Vec<char> = digits.fraction_digits().iter().map(map).collect();
    while fraction.len() < sp.min_fraction {
        fraction.push(df.zero_digit);
    }
    let mut out = prefix;
    out.push_str(&insert_grouping(&integer, &sp.integer_grouping, sp.integer_digit_positions, df.grouping_separator));
    if !fraction.is_empty() {
        out.push(df.decimal_separator);
        let mut separators = sp.fraction_grouping.iter().skip_while(|i| **i == 0).peekable();
        for (i, c) in fraction.iter().enumerate() {
            if separators.next_if(|separator| **separator == i).is_some() {
                out.push(df.grouping_separator);
            }
            out.push(*c);
        }
    }
    if let Some(min_exponent) = sp.exponent {
        out.push(df.exponent_separator);
        if exponent < 0 {
            out.push(df.minus_sign);
        }
        let mut e: Vec<char> = exponent.unsigned_abs().to_string().bytes().map(|b| map(&(b - b'0'))).collect();
        if e.len() < min_exponent {
            e.splice(0..0, vec![df.zero_digit; min_exponent - e.len()]);
        }
        out.extend(e);
    }
    out.push_str(&suffix);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(v: f64, picture: &str) -> String {
        format_number(Some(&AtomicValue::Double(v)), picture, &DecimalFormat::default()).unwrap()
    }

    fn d(v: &str, picture: &str) -> String {
        let value = AtomicValue::Decimal(nimloth_xdm::Decimal::parse(v).unwrap());
        format_number(Some(&value), picture, &DecimalFormat::default()).unwrap()
    }

    #[test]
    fn spec_examples() {
        assert_eq!(d("12345.6", "#,###.00"), "12,345.60");
        assert_eq!(d("12345678.9", "9,999.99"), "12,345,678.90");
        assert_eq!(d("123.9", "9999"), "0124");
        assert_eq!(d("0.14", "01%"), "14%");
        assert_eq!(d("-6", "000"), "-006");
        assert_eq!(f(1234.5678, "#,##0.00"), "1,234.57");
        assert_eq!(f(1234.5678, "00.000e0"), "12.346e2");
        assert_eq!(f(0.234, "0.0e0"), "2.3e-1");
        assert_eq!(f(0.234, "#.00e0"), "0.23e0");
        assert_eq!(f(0.234, ".00e0"), ".23e0");
        assert_eq!(d("1234.5678", "#,##0.##"), "1,234.57");
        assert_eq!(f(f64::NAN, "0"), "NaN");
        assert_eq!(f(f64::NEG_INFINITY, "0"), "-Infinity");
        assert_eq!(f(-1.0, "0;(0)"), "(1)");
        // Only the selected sub-picture scales the value.
        assert_eq!(f(-0.5, "0%;(0.0)"), "(0.5)");
        assert_eq!(f(0.5, "0.0;0%"), "0.5");
        assert_eq!(f(-0.5, "0.0;0%"), "50%");
        assert_eq!(f(-0.5, "0%;0\u{2030}"), "500\u{2030}");
        assert_eq!(d("-0.5", "0%;(0.0)"), "(0.5)");
        assert_eq!(f(0.5, "#"), "0");
        assert_eq!(f(1.5, "#"), "2");
    }

    #[test]
    fn picture_errors() {
        for p in ["", "a", "0.0.0", "0;0;0", "#,", "0,,0", "0#", "#.0#0", "0%%", "0e0%", "#a0"] {
            let r = format_number(Some(&AtomicValue::Double(1.0)), p, &DecimalFormat::default());
            assert!(r.is_err_and(|e| e.is("FODF1310")), "{p}");
        }
    }
}
