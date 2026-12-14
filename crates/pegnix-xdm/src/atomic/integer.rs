//! `xs:integer` values.
//!
//! **Implementation limit:** integers are currently stored as `i128`
//! (approximately ±1.7 × 10^38). Every operation is checked; results that
//! do not fit raise `FOAR0002` or `FOCA0003` instead of overflowing.
//! Arbitrary-precision integers are scheduled for milestone 4 and will
//! replace the representation behind this type without changing its API.

use std::fmt;

/// An `xs:integer` value (see the module documentation for limits).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Integer(i128);

impl Integer {
    /// Zero.
    pub const ZERO: Integer = Integer(0);
    /// One.
    pub const ONE: Integer = Integer(1);

    /// Wraps an `i128`.
    pub const fn from_i128(v: i128) -> Self {
        Integer(v)
    }

    /// The value as `i128` (always succeeds with the current representation).
    pub fn to_i128(&self) -> Option<i128> {
        Some(self.0)
    }

    /// The value as `i64`, if it fits.
    pub fn to_i64(&self) -> Option<i64> {
        i64::try_from(self.0).ok()
    }

    /// The value as `usize`, if it fits.
    pub fn to_usize(&self) -> Option<usize> {
        usize::try_from(self.0).ok()
    }

    /// The nearest `f64`.
    pub fn to_f64(&self) -> f64 {
        self.0 as f64
    }

    /// Whether the value is zero.
    pub fn is_zero(&self) -> bool {
        self.0 == 0
    }

    /// -1, 0 or 1.
    pub fn signum(&self) -> i32 {
        self.0.signum() as i32
    }

    /// Parses the XML Schema lexical form (`[+-]?[0-9]+`), without
    /// whitespace handling. Returns `Err(true)` when the lexical form is
    /// valid but the value exceeds the implementation limit.
    pub fn parse(s: &str) -> Result<Integer, bool> {
        let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(false);
        }
        s.parse::<i128>().map(Integer).map_err(|_| true)
    }

    /// Checked addition.
    pub fn checked_add(&self, o: &Integer) -> Option<Integer> {
        self.0.checked_add(o.0).map(Integer)
    }
    /// Checked subtraction.
    pub fn checked_sub(&self, o: &Integer) -> Option<Integer> {
        self.0.checked_sub(o.0).map(Integer)
    }
    /// Checked multiplication.
    pub fn checked_mul(&self, o: &Integer) -> Option<Integer> {
        self.0.checked_mul(o.0).map(Integer)
    }
    /// Checked truncating division (`None` on zero divisor or overflow).
    pub fn checked_div(&self, o: &Integer) -> Option<Integer> {
        self.0.checked_div(o.0).map(Integer)
    }
    /// Checked remainder with the sign of the dividend.
    pub fn checked_rem(&self, o: &Integer) -> Option<Integer> {
        self.0.checked_rem(o.0).map(Integer)
    }
    /// Checked negation.
    pub fn checked_neg(&self) -> Option<Integer> {
        self.0.checked_neg().map(Integer)
    }
    /// Absolute value (checked).
    pub fn checked_abs(&self) -> Option<Integer> {
        self.0.checked_abs().map(Integer)
    }
}

impl fmt::Display for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

macro_rules! from_primitive {
    ($($t:ty),*) => {$(
        impl From<$t> for Integer {
            fn from(v: $t) -> Self { Integer(i128::from(v)) }
        }
    )*};
}
from_primitive!(i8, i16, i32, i64, u8, u16, u32, u64);

impl From<usize> for Integer {
    fn from(v: usize) -> Self {
        // usize is at most 64 bits on every supported platform.
        Integer(v as i128)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        assert_eq!(Integer::parse("+42"), Ok(Integer(42)));
        assert_eq!(Integer::parse("-0"), Ok(Integer(0)));
        assert_eq!(Integer::parse("4 2"), Err(false));
        assert_eq!(Integer::parse("+"), Err(false));
        assert_eq!(Integer::parse("1e3"), Err(false));
        assert_eq!(Integer::parse(&"9".repeat(60)), Err(true));
    }

    #[test]
    fn checked() {
        let max = Integer(i128::MAX);
        assert!(max.checked_add(&Integer::ONE).is_none());
        assert!(Integer(1).checked_div(&Integer::ZERO).is_none());
        assert_eq!(Integer(-7).checked_rem(&Integer(2)), Some(Integer(-1)));
    }
}
