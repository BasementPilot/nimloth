//! Exact `xs:decimal` arithmetic.
//!
//! A decimal is `mantissa × 10^-scale` with an `i128` mantissa, kept in
//! normalized form (no trailing fractional zeros). `f64` is never used to
//! represent decimal values.
//!
//! Implementation-defined behaviour (documented in `CONFORMANCE.md`):
//! * up to 38 significant decimal digits are supported; values that need
//!   more digits raise `FOCA0006` (casting) or `FOAR0002` (arithmetic);
//! * `div` produces at least [`Decimal::DIVISION_SCALE`] fractional digits,
//!   rounded half-to-even;
//! * products that would need more than [`Decimal::MAX_SCALE`] fractional
//!   digits are rounded half-to-even.

use std::cmp::Ordering;
use std::fmt;

use super::Integer;

const POW10: [i128; 39] = {
    let mut table = [1i128; 39];
    let mut i = 1;
    while i < 39 {
        table[i] = table[i - 1] * 10;
        i += 1;
    }
    table
};

fn pow10(n: u32) -> Option<i128> {
    POW10.get(n as usize).copied()
}

/// Rounding modes used by `fn:round`, `fn:floor`, `fn:ceiling`,
/// `fn:round-half-to-even` and internal precision reduction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundingMode {
    /// Towards negative infinity.
    Floor,
    /// Towards positive infinity.
    Ceiling,
    /// Towards zero.
    Truncate,
    /// To nearest, ties towards positive infinity (`fn:round`).
    HalfUp,
    /// To nearest, ties to even (`fn:round-half-to-even`).
    HalfEven,
}

/// An exact `xs:decimal` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Decimal {
    mantissa: i128,
    scale: u32,
}

/// Errors from parsing a decimal lexical form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecimalParseError {
    /// Not a valid lexical form.
    Invalid,
    /// Valid lexical form, but more digits than supported.
    TooManyDigits,
}

impl Decimal {
    /// Zero.
    pub const ZERO: Decimal = Decimal { mantissa: 0, scale: 0 };
    /// Maximum number of fractional digits retained.
    pub const MAX_SCALE: u32 = 36;
    /// Minimum number of fractional digits produced by division.
    pub const DIVISION_SCALE: u32 = 18;

    fn normalized(mut mantissa: i128, mut scale: u32) -> Decimal {
        if mantissa == 0 {
            return Decimal::ZERO;
        }
        while scale > 0 && mantissa % 10 == 0 {
            mantissa /= 10;
            scale -= 1;
        }
        Decimal { mantissa, scale }
    }

    /// Builds a decimal from a mantissa and scale, rounding half-to-even if
    /// the scale exceeds [`Decimal::MAX_SCALE`].
    pub fn from_parts(mantissa: i128, scale: u32) -> Decimal {
        let d = Decimal::normalized(mantissa, scale);
        if d.scale > Self::MAX_SCALE {
            d.round(i64::from(Self::MAX_SCALE), RoundingMode::HalfEven).unwrap_or(Decimal::ZERO)
        } else {
            d
        }
    }

    /// Converts an integer exactly.
    pub fn from_integer(i: &Integer) -> Option<Decimal> {
        i.to_i128().map(|m| Decimal::normalized(m, 0))
    }

    /// The mantissa.
    pub fn mantissa(&self) -> i128 {
        self.mantissa
    }

    /// The number of fractional digits.
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// Whether the value is zero.
    pub fn is_zero(&self) -> bool {
        self.mantissa == 0
    }

    /// Whether the value has no fractional part.
    pub fn is_integral(&self) -> bool {
        self.scale == 0
    }

    /// -1, 0 or 1.
    pub fn signum(&self) -> i32 {
        self.mantissa.signum() as i32
    }

    /// Parses the XML Schema `xs:decimal` lexical form
    /// (`[+-]?(\d+(\.\d*)?|\.\d+)`), without whitespace handling.
    pub fn parse(s: &str) -> Result<Decimal, DecimalParseError> {
        let (negative, body) = match s.as_bytes().first() {
            Some(b'-') => (true, &s[1..]),
            Some(b'+') => (false, &s[1..]),
            _ => (false, s),
        };
        let (int_part, frac_part) = match body.split_once('.') {
            Some((i, f)) => (i, f),
            None => (body, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return Err(DecimalParseError::Invalid);
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit()) || !frac_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(DecimalParseError::Invalid);
        }
        let int_part = int_part.trim_start_matches('0');
        let frac_part = frac_part.trim_end_matches('0');
        let mut mantissa: i128 = 0;
        for b in int_part.bytes().chain(frac_part.bytes()) {
            mantissa = mantissa
                .checked_mul(10)
                .and_then(|m| m.checked_add(i128::from(b - b'0')))
                .ok_or(DecimalParseError::TooManyDigits)?;
        }
        let scale = u32::try_from(frac_part.len()).map_err(|_| DecimalParseError::TooManyDigits)?;
        if scale > Self::MAX_SCALE {
            return Err(DecimalParseError::TooManyDigits);
        }
        Ok(Decimal::normalized(if negative { -mantissa } else { mantissa }, scale))
    }

    /// Parses a decimal lexical form, rounding (half-to-even) fractional
    /// digits beyond the supported precision instead of failing. Fails with
    /// [`DecimalParseError::TooManyDigits`] only when the integer part
    /// itself does not fit. Used for XPath numeric literals.
    pub fn parse_rounded(s: &str) -> Result<Decimal, DecimalParseError> {
        match Decimal::parse(s) {
            Err(DecimalParseError::TooManyDigits) => {}
            other => return other,
        }
        let (negative, body) = match s.as_bytes().first() {
            Some(b'-') => (true, &s[1..]),
            Some(b'+') => (false, &s[1..]),
            _ => (false, s),
        };
        let (int_part, frac_part) = body.split_once('.').unwrap_or((body, ""));
        let int_part = int_part.trim_start_matches('0');
        let mut mantissa: i128 = 0;
        for b in int_part.bytes() {
            mantissa = mantissa
                .checked_mul(10)
                .and_then(|m| m.checked_add(i128::from(b - b'0')))
                .ok_or(DecimalParseError::TooManyDigits)?;
        }
        let mut scale = 0u32;
        let mut digits = frac_part.bytes().map(|b| i128::from(b - b'0')).peekable();
        while let Some(&d) = digits.peek() {
            let next = mantissa.checked_mul(10).and_then(|m| m.checked_add(d));
            match next {
                Some(m) if scale < Self::MAX_SCALE && m < POW10[38] => {
                    mantissa = m;
                    scale += 1;
                    digits.next();
                }
                _ => break,
            }
        }
        // Round using the first dropped digit and whether any later digit
        // is non-zero (half-to-even).
        if let Some(first) = digits.next() {
            let rest_nonzero = digits.any(|d| d != 0);
            let round_up = first > 5 || (first == 5 && (rest_nonzero || mantissa % 2 == 1));
            if round_up {
                mantissa = mantissa.checked_add(1).ok_or(DecimalParseError::TooManyDigits)?;
            }
        }
        Ok(Decimal::normalized(if negative { -mantissa } else { mantissa }, scale))
    }

    /// Converts from a double using its shortest round-trip decimal
    /// representation. Returns `None` for NaN, infinities and values out of
    /// range.
    pub fn from_f64(v: f64) -> Option<Decimal> {
        if !v.is_finite() {
            return None;
        }
        Self::from_scientific(&format!("{v:e}"))
    }

    /// Converts from a float using its shortest round-trip representation.
    pub fn from_f32(v: f32) -> Option<Decimal> {
        if !v.is_finite() {
            return None;
        }
        Self::from_scientific(&format!("{v:e}"))
    }

    /// Parses Rust's `{:e}` output, e.g. `-1.25e-3`.
    fn from_scientific(s: &str) -> Option<Decimal> {
        let (mant, exp) = s.split_once('e')?;
        let exp: i64 = exp.parse().ok()?;
        let base = Decimal::parse(mant).ok()?;
        if exp >= 0 {
            let factor = pow10(u32::try_from(exp).ok()?)?;
            let m = base.mantissa.checked_mul(factor)?;
            Some(Decimal::from_parts(m, base.scale))
        } else {
            let scale = i64::from(base.scale) + (-exp);
            if scale > i64::from(Self::MAX_SCALE) {
                // Round away the digits we cannot keep.
                let wide = Decimal { mantissa: base.mantissa, scale: 0 };
                let shift = scale - i64::from(Self::MAX_SCALE);
                let reduced = wide.round(-shift, RoundingMode::HalfEven)?;
                let m = reduced.mantissa / pow10(u32::try_from(shift).ok()?).unwrap_or(1);
                Some(Decimal::from_parts(m, Self::MAX_SCALE))
            } else {
                Some(Decimal::from_parts(base.mantissa, u32::try_from(scale).ok()?))
            }
        }
    }

    /// The nearest double.
    pub fn to_f64(&self) -> f64 {
        self.to_string().parse().unwrap_or(f64::NAN)
    }

    /// The nearest float.
    pub fn to_f32(&self) -> f32 {
        self.to_string().parse().unwrap_or(f32::NAN)
    }

    /// Truncates towards zero to an integer.
    pub fn trunc_to_integer(&self) -> Integer {
        let divisor = pow10(self.scale).unwrap_or(1);
        Integer::from_i128(self.mantissa / divisor)
    }

    fn align(a: &Decimal, b: &Decimal) -> Option<(i128, i128, u32)> {
        let scale = a.scale.max(b.scale);
        let am = a.mantissa.checked_mul(pow10(scale - a.scale)?)?;
        let bm = b.mantissa.checked_mul(pow10(scale - b.scale)?)?;
        Some((am, bm, scale))
    }

    /// Checked addition.
    pub fn checked_add(&self, o: &Decimal) -> Option<Decimal> {
        let (a, b, s) = Self::align(self, o)?;
        Some(Decimal::normalized(a.checked_add(b)?, s))
    }

    /// Checked subtraction.
    pub fn checked_sub(&self, o: &Decimal) -> Option<Decimal> {
        let (a, b, s) = Self::align(self, o)?;
        Some(Decimal::normalized(a.checked_sub(b)?, s))
    }

    /// Checked multiplication.
    pub fn checked_mul(&self, o: &Decimal) -> Option<Decimal> {
        let m = self.mantissa.checked_mul(o.mantissa)?;
        Some(Decimal::from_parts(m, self.scale + o.scale))
    }

    /// Checked division; `None` on division by zero or overflow.
    pub fn checked_div(&self, o: &Decimal) -> Option<Decimal> {
        if o.mantissa == 0 {
            return None;
        }
        let target = Self::DIVISION_SCALE.max(self.scale);
        // result scale = self.scale + k - o.scale = target
        let mut k = target + o.scale - self.scale;
        let mut numerator = None;
        while numerator.is_none() {
            numerator = pow10(k).and_then(|p| self.mantissa.checked_mul(p));
            if numerator.is_none() {
                if k == 0 {
                    return None;
                }
                k -= 1;
            }
        }
        let numerator = numerator?;
        let quotient = numerator / o.mantissa;
        let remainder = numerator % o.mantissa;
        let quotient = round_quotient(quotient, remainder, o.mantissa, RoundingMode::HalfEven)?;
        let scale = i64::from(self.scale) + i64::from(k) - i64::from(o.scale);
        if scale >= 0 {
            Some(Decimal::from_parts(quotient, u32::try_from(scale).ok()?))
        } else {
            let factor = pow10(u32::try_from(-scale).ok()?)?;
            Some(Decimal::normalized(quotient.checked_mul(factor)?, 0))
        }
    }

    /// Integer division truncating towards zero (`idiv`).
    pub fn checked_idiv(&self, o: &Decimal) -> Option<Integer> {
        let (a, b, _) = Self::align(self, o)?;
        a.checked_div(b).map(Integer::from_i128)
    }

    /// Remainder with the sign of the dividend (`mod`).
    pub fn checked_rem(&self, o: &Decimal) -> Option<Decimal> {
        let (a, b, s) = Self::align(self, o)?;
        Some(Decimal::normalized(a.checked_rem(b)?, s))
    }

    /// Negation.
    pub fn checked_neg(&self) -> Option<Decimal> {
        Some(Decimal { mantissa: self.mantissa.checked_neg()?, scale: self.scale })
    }

    /// Absolute value.
    pub fn checked_abs(&self) -> Option<Decimal> {
        Some(Decimal { mantissa: self.mantissa.checked_abs()?, scale: self.scale })
    }

    /// Rounds to `precision` fractional digits (negative precision rounds
    /// to a power of ten) using `mode`. `None` on overflow.
    pub fn round(&self, precision: i64, mode: RoundingMode) -> Option<Decimal> {
        if precision >= i64::from(self.scale) {
            return Some(*self);
        }
        let drop = i64::from(self.scale) - precision;
        let (quotient, remainder, divisor) = match u32::try_from(drop).ok().and_then(pow10) {
            Some(divisor) => (self.mantissa / divisor, self.mantissa % divisor, divisor),
            // Dropping more than 38 digits: every representable value is
            // smaller than the divisor.
            None => (0, self.mantissa, i128::MAX),
        };
        let rounded = round_quotient(quotient, remainder, divisor, mode)?;
        if precision >= 0 {
            Some(Decimal::normalized(rounded, u32::try_from(precision).ok()?))
        } else {
            let factor = pow10(u32::try_from(-precision).ok()?)?;
            if rounded == 0 {
                return Some(Decimal::ZERO);
            }
            Some(Decimal::normalized(rounded.checked_mul(factor)?, 0))
        }
    }
}

/// Adjusts a truncated quotient given its remainder and divisor.
fn round_quotient(q: i128, r: i128, divisor: i128, mode: RoundingMode) -> Option<i128> {
    if r == 0 {
        return Some(q);
    }
    // The sign of the exact result.
    let negative = (r < 0) != (divisor < 0);
    let r = r.unsigned_abs();
    let d = divisor.unsigned_abs();
    let twice = r.checked_mul(2);
    let half_cmp = match twice {
        Some(t) => t.cmp(&d),
        None => Ordering::Greater,
    };
    let away = match mode {
        RoundingMode::Truncate => false,
        RoundingMode::Floor => negative,
        RoundingMode::Ceiling => !negative,
        RoundingMode::HalfUp => match half_cmp {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => !negative,
        },
        RoundingMode::HalfEven => match half_cmp {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => q % 2 != 0,
        },
    };
    if away { if negative { q.checked_sub(1) } else { q.checked_add(1) } } else { Some(q) }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let sa = self.mantissa.signum();
        let sb = other.mantissa.signum();
        if sa != sb {
            return sa.cmp(&sb);
        }
        // Compare integer parts, then fractional parts scaled to a common
        // scale; this cannot overflow (fractions stay below 10^38).
        let pa = pow10(self.scale).unwrap_or(1);
        let pb = pow10(other.scale).unwrap_or(1);
        let (ia, fa) = (self.mantissa / pa, self.mantissa % pa);
        let (ib, fb) = (other.mantissa / pb, other.mantissa % pb);
        let scale = self.scale.max(other.scale);
        let fa = fa * pow10(scale - self.scale).unwrap_or(1);
        let fb = fb * pow10(scale - other.scale).unwrap_or(1);
        ia.cmp(&ib).then(fa.cmp(&fb))
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The canonical representation (F&O §19.1.2.2): no exponent, no trailing
/// fractional zeros and no decimal point for integral values.
impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digits = self.mantissa.unsigned_abs().to_string();
        let sign = if self.mantissa < 0 { "-" } else { "" };
        let scale = self.scale as usize;
        if scale == 0 {
            write!(f, "{sign}{digits}")
        } else if digits.len() > scale {
            let (i, frac) = digits.split_at(digits.len() - scale);
            write!(f, "{sign}{i}.{frac}")
        } else {
            write!(f, "{sign}0.{}{digits}", "0".repeat(scale - digits.len()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        Decimal::parse(s).unwrap()
    }

    #[test]
    fn parse_and_format() {
        assert_eq!(d("1.50").to_string(), "1.5");
        assert_eq!(d("-0.000").to_string(), "0");
        assert_eq!(d(".5").to_string(), "0.5");
        assert_eq!(d("5.").to_string(), "5");
        assert_eq!(d("-0.0012").to_string(), "-0.0012");
        assert_eq!(d("+0012.30").to_string(), "12.3");
        assert_eq!(Decimal::parse("."), Err(DecimalParseError::Invalid));
        assert_eq!(Decimal::parse("1e3"), Err(DecimalParseError::Invalid));
        assert_eq!(Decimal::parse(&"9".repeat(50)), Err(DecimalParseError::TooManyDigits));
        assert_eq!(Decimal::parse_rounded(&format!("0.{}1", "0".repeat(100))).unwrap(), Decimal::ZERO);
        assert_eq!(
            Decimal::parse_rounded("1.23456789012345678901234567890123456789").unwrap().to_string(),
            "1.234567890123456789012345678901234568"
        );
        assert_eq!(Decimal::parse_rounded(&format!("{}.1", "9".repeat(50))), Err(DecimalParseError::TooManyDigits));
    }

    #[test]
    fn arithmetic() {
        assert_eq!(d("0.1").checked_add(&d("0.2")).unwrap(), d("0.3"));
        assert_eq!(d("1.5").checked_mul(&d("2")).unwrap(), d("3"));
        assert_eq!(d("1").checked_div(&d("3")).unwrap().to_string(), "0.333333333333333333");
        assert_eq!(d("2").checked_div(&d("3")).unwrap().to_string(), "0.666666666666666667");
        assert_eq!(d("10").checked_div(&d("4")).unwrap(), d("2.5"));
        assert!(d("1").checked_div(&Decimal::ZERO).is_none());
        assert_eq!(d("-7.5").checked_rem(&d("2")).unwrap(), d("-1.5"));
        assert_eq!(d("7.5").checked_idiv(&d("2")).unwrap(), Integer::from(3));
    }

    #[test]
    fn ordering() {
        assert!(d("1.05") < d("1.5"));
        assert!(d("-1.5") < d("-1.2"));
        assert!(d("-0.5") > d("-1.2"));
        assert!(d("10") > d("9.999"));
    }

    #[test]
    fn rounding() {
        assert_eq!(d("2.5").round(0, RoundingMode::HalfUp).unwrap(), d("3"));
        assert_eq!(d("-2.5").round(0, RoundingMode::HalfUp).unwrap(), d("-2"));
        assert_eq!(d("2.5").round(0, RoundingMode::HalfEven).unwrap(), d("2"));
        assert_eq!(d("3.5").round(0, RoundingMode::HalfEven).unwrap(), d("4"));
        assert_eq!(d("-1.1").round(0, RoundingMode::Floor).unwrap(), d("-2"));
        assert_eq!(d("-1.1").round(0, RoundingMode::Ceiling).unwrap(), d("-1"));
        assert_eq!(d("1234.5").round(-2, RoundingMode::HalfUp).unwrap(), d("1200"));
        assert_eq!(d("1.2345").round(2, RoundingMode::HalfEven).unwrap(), d("1.23"));
    }

    #[test]
    fn doubles() {
        assert_eq!(Decimal::from_f64(0.1).unwrap(), d("0.1"));
        assert_eq!(Decimal::from_f64(1.5e10).unwrap(), d("15000000000"));
        assert_eq!(Decimal::from_f64(-2.5e-3).unwrap(), d("-0.0025"));
        assert!(Decimal::from_f64(f64::NAN).is_none());
        assert_eq!(d("0.1").to_f64(), 0.1);
    }
}
