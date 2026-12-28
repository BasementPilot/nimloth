//! Exact `xs:decimal` arithmetic with arbitrary precision.
//!
//! A decimal is `mantissa × 10^-scale` with an arbitrary-precision
//! [`Integer`] mantissa, kept normalized (no trailing fractional zeros).
//! `f64` is never used to represent decimal values.
//!
//! Implementation-defined behaviour (documented in `CONFORMANCE.md`):
//! * addition, subtraction and multiplication are exact, but products have no more than
//!   [`Decimal::MAX_SCALE`] fractional digits, rounded half-to-even;
//! * `div` produces `max(18, scale of either operand)` fractional digits,
//!   rounded half-to-even;
//! * values are bounded by the size limit of [`Integer`].

use std::cmp::Ordering;
use std::fmt;

use super::Integer;

/// Rounding modes used by `fn:round`, `fn:floor`, `fn:ceiling`,
/// `fn:round-half-to-even` and division.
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
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Decimal {
    mantissa: Integer,
    scale: u32,
}

/// Errors from parsing a decimal lexical form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecimalParseError {
    /// Not a valid lexical form.
    Invalid,
    /// Valid lexical form, but beyond the implementation's size limit.
    TooManyDigits,
}

fn pow10(n: u32) -> Option<Integer> {
    Integer::pow10(n)
}

impl Decimal {
    /// Zero.
    pub const ZERO: Decimal = Decimal { mantissa: Integer::ZERO, scale: 0 };
    /// Minimum number of fractional digits produced by division.
    pub const DIVISION_SCALE: u32 = 18;
    /// Maximum number of fractional digits: the powers of ten are integers up to there.
    pub const MAX_SCALE: u32 = (Integer::MAX_BITS * 3 / 10) as u32;

    fn normalized(mut mantissa: Integer, mut scale: u32) -> Decimal {
        if mantissa.is_zero() {
            return Decimal::ZERO;
        }
        // Twice as many zeros each time, and then fewer again: one by one would take the square of their number.
        let (mut zeros, mut grows) = (1, true);
        while zeros > 0 {
            let divided =
                if zeros <= scale { pow10(zeros).and_then(|power| mantissa.checked_divrem(&power)) } else { None };
            match divided {
                Some((q, r)) if r.is_zero() => {
                    mantissa = q;
                    scale -= zeros;
                    if grows {
                        zeros *= 2;
                    }
                }
                _ => {
                    grows = false;
                    zeros /= 2;
                }
            }
        }
        Decimal { mantissa, scale }
    }

    /// `mantissa × 10^-scale`.
    pub fn from_parts(mantissa: i128, scale: u32) -> Decimal {
        Decimal::normalized(Integer::from_i128(mantissa), scale)
    }

    /// Converts an integer exactly.
    pub fn from_integer(i: &Integer) -> Option<Decimal> {
        Some(Decimal::normalized(i.clone(), 0))
    }

    /// The number of fractional digits.
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// Whether the value is zero.
    pub fn is_zero(&self) -> bool {
        self.mantissa.is_zero()
    }

    /// Whether the value has no fractional part.
    pub fn is_integral(&self) -> bool {
        self.scale == 0
    }

    /// The value as an integer, if it has no fractional part.
    pub fn as_integer(&self) -> Option<&Integer> {
        self.is_integral().then_some(&self.mantissa)
    }

    /// -1, 0 or 1.
    pub fn signum(&self) -> i32 {
        self.mantissa.signum()
    }

    /// Parses the XML Schema `xs:decimal` lexical form
    /// (`[+-]?(\d+(\.\d*)?|\.\d+)`), without whitespace handling.
    pub fn parse(s: &str) -> Result<Decimal, DecimalParseError> {
        let (sign, body) = match s.as_bytes().first() {
            Some(b'-') => ("-", &s[1..]),
            Some(b'+') => ("", &s[1..]),
            _ => ("", s),
        };
        let (int_part, frac_part) = body.split_once('.').unwrap_or((body, ""));
        if int_part.is_empty() && frac_part.is_empty() {
            return Err(DecimalParseError::Invalid);
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit()) || !frac_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(DecimalParseError::Invalid);
        }
        let frac_part = frac_part.trim_end_matches('0');
        let digits = format!("{sign}{int_part}{frac_part}");
        let digits = if digits.is_empty() || digits == "-" { format!("{digits}0") } else { digits };
        let mantissa = Integer::parse(&digits)
            .map_err(|too_big| if too_big { DecimalParseError::TooManyDigits } else { DecimalParseError::Invalid })?;
        let scale = u32::try_from(frac_part.len()).map_err(|_| DecimalParseError::TooManyDigits)?;
        let parsed = Decimal::normalized(mantissa, scale);
        if parsed.scale > Self::MAX_SCALE { Err(DecimalParseError::TooManyDigits) } else { Ok(parsed) }
    }

    /// Parses a decimal literal. With arbitrary precision this is the same
    /// as [`Decimal::parse`]; it only fails beyond the size limit.
    pub fn parse_rounded(s: &str) -> Result<Decimal, DecimalParseError> {
        Decimal::parse(s)
    }

    /// Converts from a double using its shortest round-trip decimal
    /// representation. `None` for NaN and infinities.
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

    /// Parses Rust's `{:e}` output, e.g. `-1.25e-3`, exactly.
    fn from_scientific(s: &str) -> Option<Decimal> {
        let (mant, exp) = s.split_once('e')?;
        let exp: i64 = exp.parse().ok()?;
        let base = Decimal::parse(mant).ok()?;
        let scale = i64::from(base.scale) - exp;
        if scale >= 0 {
            Some(Decimal::normalized(base.mantissa, u32::try_from(scale).ok()?))
        } else {
            let factor = pow10(u32::try_from(-scale).ok()?)?;
            Some(Decimal::normalized(base.mantissa.checked_mul(&factor)?, 0))
        }
    }

    /// The exact value of a finite double (every binary fraction has a
    /// finite decimal expansion): `m × 2^-k = m × 5^k × 10^-k`.
    pub fn from_f64_exact(v: f64) -> Option<Decimal> {
        if !v.is_finite() {
            return None;
        }
        if v == 0.0 {
            return Some(Decimal::ZERO);
        }
        let bits = v.to_bits();
        let negative = bits >> 63 == 1;
        let exponent = ((bits >> 52) & 0x7ff) as i64;
        let fraction = (bits & ((1 << 52) - 1)) as i128;
        let (mantissa, exp) = if exponent == 0 { (fraction, -1074) } else { (fraction | (1 << 52), exponent - 1075) };
        let m = Integer::from_i128(if negative { -mantissa } else { mantissa });
        if exp >= 0 {
            let factor = Integer::from_f64_integral(2f64.powi(exp as i32))?;
            return Some(Decimal::normalized(m.checked_mul(&factor)?, 0));
        }
        let k = u32::try_from(-exp).ok()?;
        let mut five = Integer::ONE;
        let base = Integer::from_i128(5);
        for _ in 0..k {
            five = five.checked_mul(&base)?;
        }
        Some(Decimal::normalized(m.checked_mul(&five)?, k))
    }

    /// The nearest double.
    pub fn to_f64(&self) -> f64 {
        // Both are exact then, and a division rounds once.
        if let (Some(m), Some(p)) = (self.mantissa.to_i128(), EXACT_POWERS.get(self.scale as usize)) {
            if m.unsigned_abs() <= 1 << 53 {
                return m as f64 / p;
            }
        }
        self.to_string().parse().unwrap_or(f64::NAN)
    }

    /// The nearest float.
    pub fn to_f32(&self) -> f32 {
        self.to_string().parse().unwrap_or(f32::NAN)
    }

    /// Truncates towards zero to an integer.
    pub fn trunc_to_integer(&self) -> Integer {
        match pow10(self.scale).and_then(|p| self.mantissa.checked_div(&p)) {
            Some(q) => q,
            None => Integer::ZERO,
        }
    }

    fn align(a: &Decimal, b: &Decimal) -> Option<(Integer, Integer, u32)> {
        let scale = a.scale.max(b.scale);
        let am = a.mantissa.checked_mul(&pow10(scale - a.scale)?)?;
        let bm = b.mantissa.checked_mul(&pow10(scale - b.scale)?)?;
        Some((am, bm, scale))
    }

    /// Addition (`None` beyond the size limit).
    pub fn checked_add(&self, o: &Decimal) -> Option<Decimal> {
        let (a, b, s) = Self::align(self, o)?;
        Some(Decimal::normalized(a.checked_add(&b)?, s))
    }

    /// Subtraction.
    pub fn checked_sub(&self, o: &Decimal) -> Option<Decimal> {
        let (a, b, s) = Self::align(self, o)?;
        Some(Decimal::normalized(a.checked_sub(&b)?, s))
    }

    /// Multiplication, exact up to [`Decimal::MAX_SCALE`] digits. What is smaller becomes zero (F&O §4.2).
    pub fn checked_mul(&self, o: &Decimal) -> Option<Decimal> {
        let m = self.mantissa.checked_mul(&o.mantissa)?;
        let product = Decimal::normalized(m, self.scale.checked_add(o.scale)?);
        product.round(i64::from(Self::MAX_SCALE), RoundingMode::HalfEven)
    }

    /// Division rounded half-to-even to `max(18, operand scales)` digits;
    /// `None` on division by zero or overflow.
    pub fn checked_div(&self, o: &Decimal) -> Option<Decimal> {
        if o.is_zero() {
            return None;
        }
        let target = Self::DIVISION_SCALE.max(self.scale).max(o.scale);
        let k = target.checked_add(o.scale)?.checked_sub(self.scale)?;
        let numerator = self.mantissa.checked_mul(&pow10(k)?)?;
        let (q, r) = numerator.checked_divrem(&o.mantissa)?;
        let q = round_quotient(q, &r, &o.mantissa, RoundingMode::HalfEven)?;
        Some(Decimal::normalized(q, target))
    }

    /// The size of a large value in 32-bit words, else 0. Arithmetic aligns
    /// the scales, so a large scale (9 digits per word) counts as well.
    pub(crate) fn words(&self) -> u64 {
        self.mantissa.words().max(u64::from(self.scale) / 9)
    }

    /// Integer division truncating towards zero (`idiv`).
    pub fn checked_idiv(&self, o: &Decimal) -> Option<Integer> {
        let (a, b, _) = Self::align(self, o)?;
        a.checked_div(&b)
    }

    /// Remainder with the sign of the dividend (`mod`).
    pub fn checked_rem(&self, o: &Decimal) -> Option<Decimal> {
        let (a, b, s) = Self::align(self, o)?;
        Some(Decimal::normalized(a.checked_rem(&b)?, s))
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
    /// to a power of ten) using `mode`. `None` beyond the size limit.
    pub fn round(&self, precision: i64, mode: RoundingMode) -> Option<Decimal> {
        if precision >= i64::from(self.scale) {
            return Some(self.clone());
        }
        let drop = i64::from(self.scale) - precision;
        let digits = self.mantissa.to_string().trim_start_matches('-').len() as i64;
        let (q, r, divisor) = if drop > digits + 1 {
            // Every digit is dropped and the divisor exceeds twice the value.
            (Integer::ZERO, self.mantissa.clone(), None)
        } else {
            let d = pow10(u32::try_from(drop).ok()?)?;
            let (q, r) = self.mantissa.checked_divrem(&d)?;
            (q, r, Some(d))
        };
        let rounded = match divisor {
            Some(d) => round_quotient(q, &r, &d, mode)?,
            None => round_tiny(&r, mode),
        };
        if precision >= 0 {
            Some(Decimal::normalized(rounded, u32::try_from(precision).ok()?))
        } else {
            if rounded.is_zero() {
                return Some(Decimal::ZERO);
            }
            let factor = pow10(u32::try_from(-precision).ok()?)?;
            Some(Decimal::normalized(rounded.checked_mul(&factor)?, 0))
        }
    }
}

/// Adjusts a truncated quotient `q` given remainder `r` and divisor `d`.
fn round_quotient(q: Integer, r: &Integer, d: &Integer, mode: RoundingMode) -> Option<Integer> {
    if r.is_zero() {
        return Some(q);
    }
    // The sign of the exact result.
    let negative = (r.signum() < 0) != (d.signum() < 0);
    let twice = r.checked_abs()?.checked_mul(&Integer::from_i128(2))?;
    let half = twice.cmp(&d.checked_abs()?);
    let away = match mode {
        RoundingMode::Truncate => false,
        RoundingMode::Floor => negative,
        RoundingMode::Ceiling => !negative,
        RoundingMode::HalfUp => match half {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => !negative,
        },
        RoundingMode::HalfEven => match half {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => !q.is_even(),
        },
    };
    if !away {
        return Some(q);
    }
    if negative { q.checked_sub(&Integer::ONE) } else { q.checked_add(&Integer::ONE) }
}

/// Rounding when the whole (non-zero) value is below half a unit.
fn round_tiny(r: &Integer, mode: RoundingMode) -> Integer {
    let negative = r.signum() < 0;
    match mode {
        RoundingMode::Floor if negative => Integer::from_i128(-1),
        RoundingMode::Ceiling if !negative && !r.is_zero() => Integer::ONE,
        _ => Integer::ZERO,
    }
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let sa = self.signum();
        let sb = other.signum();
        if sa != sb {
            return sa.cmp(&sb);
        }
        match Self::align(self, other) {
            Some((a, b, _)) => a.cmp(&b),
            // Beyond the size limit: the place of the first digit counts, and then the digits.
            None => {
                let digits = |d: &Decimal| d.mantissa.to_string().trim_start_matches('-').to_owned();
                let (a, b) = (digits(self), digits(other));
                let place = |digits: &str, d: &Decimal| digits.len() as i64 - i64::from(d.scale);
                let size = place(&a, self).cmp(&place(&b, other)).then_with(|| a.cmp(&b));
                if sa < 0 { size.reverse() } else { size }
            }
        }
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The powers of ten that doubles have exactly.
pub(crate) const EXACT_POWERS: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20,
    1e21, 1e22,
];

/// The canonical representation (F&O §19.1.2.2): no exponent, no trailing
/// fractional zeros and no decimal point for integral values.
impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = self.mantissa.to_string();
        let (sign, digits) = match text.strip_prefix('-') {
            Some(d) => ("-", d),
            None => ("", text.as_str()),
        };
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
        let long = format!("{}.{}", "9".repeat(50), "1".repeat(50));
        assert_eq!(d(&long).to_string(), long);
        assert_eq!(d(&format!("0.{}1", "0".repeat(100))).to_string(), format!("0.{}1", "0".repeat(100)));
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
        let big = d("12345678901234567890123456789012345678901234567890.5");
        assert_eq!(big.checked_mul(&d("2")).unwrap().to_string(), "24691357802469135780246913578024691357802469135781");
        assert_eq!(big.checked_sub(&big).unwrap(), Decimal::ZERO);
    }

    #[test]
    fn ordering() {
        assert!(d("1.05") < d("1.5"));
        assert!(d("-1.5") < d("-1.2"));
        assert!(d("-0.5") > d("-1.2"));
        assert!(d("10") > d("9.999"));
        assert!(d(&"9".repeat(60)) > d(&format!("{}.5", "9".repeat(59))));
    }

    #[test]
    fn limits() {
        // 10 to the power of -(2^n)
        let tiny = |n: u32| (0..n).fold(d("0.1"), |a, _| a.checked_mul(&a).unwrap());
        assert!(tiny(17) > tiny(18));
        assert!(tiny(17).checked_neg().unwrap() < tiny(18).checked_neg().unwrap());
        assert_eq!(tiny(18).scale(), 1 << 18);
        assert_eq!(tiny(19), Decimal::ZERO);
        assert!(d("1").checked_div(&tiny(18)).is_none());
        let (large, larger) = (d(&format!("1{}.{}1", "0".repeat(300_000), "0".repeat(10_000))), "0".repeat(311_000));
        let larger = d(&format!("1{larger}"));
        assert!(large < larger && larger > large);
        assert!(large.checked_neg().unwrap() > larger.checked_neg().unwrap());
        let digits = Decimal::MAX_SCALE as usize;
        assert!(Decimal::parse(&format!("0.{}1", "0".repeat(digits - 1))).is_ok());
        assert_eq!(Decimal::parse(&format!("0.{}1", "0".repeat(digits))), Err(DecimalParseError::TooManyDigits));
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
        assert_eq!(d("0.0001").round(-5, RoundingMode::Ceiling).unwrap(), d("100000"));
        assert_eq!(d("0.0001").round(-5, RoundingMode::HalfUp).unwrap(), Decimal::ZERO);
        assert_eq!(d("-0.0001").round(0, RoundingMode::Floor).unwrap(), d("-1"));
        assert_eq!(d("0.0001").round(0, RoundingMode::Ceiling).unwrap(), d("1"));
    }

    #[test]
    fn exact_doubles() {
        assert_eq!(Decimal::from_f64_exact(0.5).unwrap(), d("0.5"));
        assert_eq!(Decimal::from_f64_exact(-3.0).unwrap(), d("-3"));
        assert_eq!(
            Decimal::from_f64_exact(0.1).unwrap().to_string(),
            "0.1000000000000000055511151231257827021181583404541015625"
        );
        assert!(Decimal::from_f64_exact(1.1).unwrap() != d("1.1"));
        assert!(Decimal::from_f64_exact(f64::MIN_POSITIVE / 4.0).is_some());
    }

    #[test]
    fn doubles() {
        assert_eq!(Decimal::from_f64(0.1).unwrap(), d("0.1"));
        assert_eq!(Decimal::from_f64(1.5e10).unwrap(), d("15000000000"));
        assert_eq!(Decimal::from_f64(-2.5e-3).unwrap(), d("-0.0025"));
        assert_eq!(Decimal::from_f64(1e300).unwrap().to_string(), format!("1{}", "0".repeat(300)));
        assert!(Decimal::from_f64(f64::NAN).is_none());
        assert_eq!(d("0.1").to_f64(), 0.1);
    }
}
