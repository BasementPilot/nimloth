//! `xs:integer` values with arbitrary precision.
//!
//! Values that fit in `i128` use a fast inline representation; larger values
//! use [`BigInt`]. The representation is normalized, so equality and hashing
//! are structural.
//!
//! **Implementation limit:** values are limited to [`Integer::MAX_BITS`]
//! bits (about 315,000 decimal digits) to bound memory and time; operations
//! that would exceed it return `None` (reported as `FOAR0002`).

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use super::bigint::BigInt;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Repr {
    Small(i128),
    Big(Arc<BigInt>),
}

/// An `xs:integer` value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Integer(Repr);

impl Integer {
    /// Zero.
    pub const ZERO: Integer = Integer(Repr::Small(0));
    /// One.
    pub const ONE: Integer = Integer(Repr::Small(1));
    /// Maximum magnitude in bits.
    pub const MAX_BITS: u64 = 1 << 20;
    /// How many digits the largest value has.
    const MAX_DIGITS: u64 = Self::MAX_BITS * 30_103 / 100_000 + 1;

    /// The size in 32-bit words if the value does not fit an `i128`, else 0.
    pub(crate) fn words(&self) -> u64 {
        match &self.0 {
            Repr::Small(_) => 0,
            Repr::Big(b) => b.bits().div_ceil(32),
        }
    }

    /// Wraps an `i128`.
    pub const fn from_i128(v: i128) -> Self {
        Integer(Repr::Small(v))
    }

    pub(crate) fn from_big(b: BigInt) -> Option<Self> {
        if b.bits() > Self::MAX_BITS {
            return None;
        }
        Some(match b.to_i128() {
            Some(v) => Integer(Repr::Small(v)),
            None => Integer(Repr::Big(Arc::new(b))),
        })
    }

    pub(crate) fn to_big(&self) -> BigInt {
        match &self.0 {
            Repr::Small(v) => BigInt::from_i128(*v),
            Repr::Big(b) => (**b).clone(),
        }
    }

    /// The value as `i128`, if it fits.
    pub fn to_i128(&self) -> Option<i128> {
        match &self.0 {
            Repr::Small(v) => Some(*v),
            Repr::Big(_) => None,
        }
    }

    /// The value as `i64`, if it fits.
    pub fn to_i64(&self) -> Option<i64> {
        self.to_i128().and_then(|v| i64::try_from(v).ok())
    }

    /// The value as `usize`, if it fits.
    pub fn to_usize(&self) -> Option<usize> {
        self.to_i128().and_then(|v| usize::try_from(v).ok())
    }

    /// The nearest `f64` (correctly rounded; ±INF when out of range).
    pub fn to_f64(&self) -> f64 {
        match &self.0 {
            Repr::Small(v) => *v as f64,
            Repr::Big(b) => {
                let (top, exponent) = b.leading_bits();
                // More than the 53 bits that are kept, so that this rounds once.
                let value = top as f64 * 2f64.powi(exponent.min(2000));
                if b.is_negative() { -value } else { value }
            }
        }
    }

    /// The nearest `f32` (correctly rounded).
    pub fn to_f32(&self) -> f32 {
        match &self.0 {
            Repr::Small(v) => *v as f32,
            Repr::Big(b) => {
                let (top, exponent) = b.leading_bits();
                let value = top as f32 * 2f32.powi(exponent.min(2000));
                if b.is_negative() { -value } else { value }
            }
        }
    }

    /// The exact value of a finite integral double.
    pub fn from_f64_integral(f: f64) -> Option<Integer> {
        if !f.is_finite() || f.fract() != 0.0 {
            return None;
        }
        if f.abs() < 1e38 {
            return Some(Integer::from_i128(f as i128));
        }
        Integer::from_big(BigInt::from_f64_integral(f))
    }

    /// Whether the value is zero.
    pub fn is_zero(&self) -> bool {
        matches!(self.0, Repr::Small(0))
    }

    /// -1, 0 or 1.
    pub fn signum(&self) -> i32 {
        match &self.0 {
            Repr::Small(v) => v.signum() as i32,
            Repr::Big(b) => {
                if b.is_negative() {
                    -1
                } else {
                    1
                }
            }
        }
    }

    /// Whether the value is even.
    pub fn is_even(&self) -> bool {
        match &self.0 {
            Repr::Small(v) => v % 2 == 0,
            Repr::Big(b) => b.divrem(&BigInt::from_i128(2)).is_some_and(|(_, r)| r.is_zero()),
        }
    }

    /// Parses the XML Schema lexical form (`[+-]?[0-9]+`), without
    /// whitespace handling. `Err(true)` means the value exceeds the
    /// implementation limit, `Err(false)` an invalid lexical form.
    pub fn parse(s: &str) -> Result<Integer, bool> {
        let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(false);
        }
        if let Ok(v) = s.parse::<i128>() {
            return Ok(Integer::from_i128(v));
        }
        // What is a little longer is too large as well: see below.
        if digits.trim_start_matches('0').len() as u64 > Self::MAX_DIGITS {
            return Err(true);
        }
        let big = BigInt::parse_digits(s).ok_or(false)?;
        Integer::from_big(big).ok_or(true)
    }

    /// `10^n`, if within limits.
    pub fn pow10(n: u32) -> Option<Integer> {
        if n <= 38 {
            return Some(Integer::from_i128(10i128.pow(n)));
        }
        if u64::from(n) >= Self::MAX_DIGITS {
            return None;
        }
        Integer::from_big(BigInt::pow10(n))
    }

    fn big_op(&self, o: &Integer, f: impl Fn(&BigInt, &BigInt) -> BigInt) -> Option<Integer> {
        Integer::from_big(f(&self.to_big(), &o.to_big()))
    }

    /// Addition (`None` beyond the size limit).
    pub fn checked_add(&self, o: &Integer) -> Option<Integer> {
        if let (Repr::Small(a), Repr::Small(b)) = (&self.0, &o.0) {
            if let Some(v) = a.checked_add(*b) {
                return Some(Integer::from_i128(v));
            }
        }
        self.big_op(o, BigInt::add)
    }

    /// Subtraction.
    pub fn checked_sub(&self, o: &Integer) -> Option<Integer> {
        if let (Repr::Small(a), Repr::Small(b)) = (&self.0, &o.0) {
            if let Some(v) = a.checked_sub(*b) {
                return Some(Integer::from_i128(v));
            }
        }
        self.big_op(o, BigInt::sub)
    }

    /// Multiplication.
    pub fn checked_mul(&self, o: &Integer) -> Option<Integer> {
        if let (Repr::Small(a), Repr::Small(b)) = (&self.0, &o.0) {
            if let Some(v) = a.checked_mul(*b) {
                return Some(Integer::from_i128(v));
            }
        }
        if self.to_big().bits() + o.to_big().bits() > Self::MAX_BITS + 1 {
            return None;
        }
        self.big_op(o, BigInt::mul)
    }

    /// Quotient and remainder, truncating towards zero (`None` for a zero
    /// divisor).
    pub fn checked_divrem(&self, o: &Integer) -> Option<(Integer, Integer)> {
        if o.is_zero() {
            return None;
        }
        if let (Repr::Small(a), Repr::Small(b)) = (&self.0, &o.0) {
            if let (Some(q), Some(r)) = (a.checked_div(*b), a.checked_rem(*b)) {
                return Some((Integer::from_i128(q), Integer::from_i128(r)));
            }
        }
        let (q, r) = self.to_big().divrem(&o.to_big())?;
        Some((Integer::from_big(q)?, Integer::from_big(r)?))
    }

    /// Truncating division (`None` on zero divisor).
    pub fn checked_div(&self, o: &Integer) -> Option<Integer> {
        self.checked_divrem(o).map(|(q, _)| q)
    }

    /// Remainder with the sign of the dividend.
    pub fn checked_rem(&self, o: &Integer) -> Option<Integer> {
        self.checked_divrem(o).map(|(_, r)| r)
    }

    /// Negation.
    pub fn checked_neg(&self) -> Option<Integer> {
        match &self.0 {
            Repr::Small(v) => match v.checked_neg() {
                Some(n) => Some(Integer::from_i128(n)),
                None => Integer::from_big(BigInt::from_i128(*v).neg()),
            },
            Repr::Big(b) => Integer::from_big(b.neg()),
        }
    }

    /// Absolute value.
    pub fn checked_abs(&self) -> Option<Integer> {
        if self.signum() < 0 { self.checked_neg() } else { Some(self.clone()) }
    }
}

impl Ord for Integer {
    fn cmp(&self, o: &Self) -> Ordering {
        match (&self.0, &o.0) {
            (Repr::Small(a), Repr::Small(b)) => a.cmp(b),
            _ => self.to_big().cmp(&o.to_big()),
        }
    }
}

impl PartialOrd for Integer {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl fmt::Display for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            // Numbers of 64 bits are quicker to write.
            Repr::Small(v) => match i64::try_from(*v) {
                Ok(v) => fmt::Display::fmt(&v, f),
                Err(_) => fmt::Display::fmt(v, f),
            },
            Repr::Big(b) => fmt::Display::fmt(b, f),
        }
    }
}

macro_rules! from_primitive {
    ($($t:ty),*) => {$(
        impl From<$t> for Integer {
            fn from(v: $t) -> Self { Integer::from_i128(i128::from(v)) }
        }
    )*};
}
from_primitive!(i8, i16, i32, i64, u8, u16, u32, u64);

impl From<usize> for Integer {
    fn from(v: usize) -> Self {
        // usize is at most 64 bits on every supported platform.
        Integer::from_i128(v as i128)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn i(s: &str) -> Integer {
        Integer::parse(s).unwrap()
    }

    #[test]
    fn as_long_as_the_limit() {
        // 2^(2^20) - 1 has 315,653 digits.
        let largest = Integer::from_big(BigInt::parse_digits(&"9".repeat(315_652)).unwrap()).unwrap();
        let text = largest.to_string();
        assert_eq!(text.len(), 315_652);
        assert!(Integer::parse(&text).unwrap() == largest);
        assert_eq!(Integer::parse(&format!("-{text}")).unwrap().to_string().len(), 315_653);
        assert!(Integer::parse(&format!("1{}", "0".repeat(315_652))).is_ok());
        assert_eq!(Integer::parse(&"9".repeat(315_653)).map(|_| ()), Err(true));
        assert_eq!(Integer::parse(&format!("1{}", "0".repeat(315_653))).map(|_| ()), Err(true));
        assert_eq!(Integer::pow10(315_652).unwrap().to_string().len(), 315_653);
        assert!(Integer::pow10(315_653).is_none());
    }

    #[test]
    fn parse() {
        assert_eq!(Integer::parse("+42"), Ok(Integer::from_i128(42)));
        assert_eq!(Integer::parse("-0"), Ok(Integer::ZERO));
        assert_eq!(Integer::parse("4 2"), Err(false));
        assert_eq!(Integer::parse("+"), Err(false));
        assert_eq!(Integer::parse("1e3"), Err(false));
        assert_eq!(i(&"9".repeat(60)).to_string(), "9".repeat(60));
        assert_eq!(Integer::parse(&"9".repeat(400_000)), Err(true));
    }

    #[test]
    fn crosses_i128_boundary() {
        let max = Integer::from_i128(i128::MAX);
        let over = max.checked_add(&Integer::ONE).unwrap();
        assert_eq!(over.to_string(), "170141183460469231731687303715884105728");
        assert_eq!(over.to_i128(), None);
        assert_eq!(over.checked_sub(&Integer::ONE).unwrap(), max);
        assert_eq!(over.checked_sub(&Integer::ONE).unwrap().to_i128(), Some(i128::MAX));
        assert!(over > max);
        let min = Integer::from_i128(i128::MIN);
        assert_eq!(min.checked_neg().unwrap(), over);
        assert_eq!(min.checked_div(&Integer::from_i128(-1)).unwrap(), over);
        assert!(Integer::ONE.checked_div(&Integer::ZERO).is_none());
        assert_eq!(Integer::from_i128(-7).checked_rem(&Integer::from_i128(2)), Some(Integer::from_i128(-1)));
    }

    #[test]
    fn big_arithmetic() {
        let a = i("123456789012345678901234567890123456789012345678901234567890");
        let b = i("1000000000000000000000000000000");
        assert_eq!(a.checked_mul(&b).unwrap().to_string(), format!("{a}{}", "0".repeat(30)));
        let (q, r) = a.checked_divrem(&b).unwrap();
        assert_eq!(q.to_string(), "123456789012345678901234567890");
        assert_eq!(r.to_string(), "123456789012345678901234567890");
        assert_eq!(Integer::pow10(50).unwrap().to_string(), format!("1{}", "0".repeat(50)));
        assert!((a.to_f64() - 1.2345678901234568e59).abs() < 1e45);
        assert_eq!(Integer::from_f64_integral(1e40).unwrap().to_string(), "10000000000000000303786028427003666890752");
    }
}
