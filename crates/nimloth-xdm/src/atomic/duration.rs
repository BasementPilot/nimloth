//! Duration values (XSD 1.1 §3.3.6, F&O 3.1 §8).
//!
//! A duration is a number of months plus a number of seconds with the same
//! sign. **Implementation limits:** months fit in `i64` and the absolute
//! number of whole seconds is below 2^63; overflow raises `FODT0002`.

use std::fmt::Write as _;

use super::{AtomicType, Decimal, Integer};
use crate::error::{Error, Result};

/// A duration value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Duration {
    pub(crate) months: i64,
    pub(crate) seconds: Decimal,
}

fn overflow() -> Error {
    Error::new("FODT0002", "duration value out of the supported range")
}

fn invalid(s: &str, t: AtomicType) -> Error {
    Error::new("FORG0001", format!("'{s}' is not a valid lexical form of xs:{}", t.local_name()))
}

fn seconds_limit() -> Decimal {
    Decimal::from_parts(i128::from(i64::MAX), 0)
}

impl Duration {
    /// The zero duration.
    pub fn zero() -> Self {
        Duration { months: 0, seconds: Decimal::ZERO }
    }

    /// A duration from months and seconds; fails on overflow or mixed signs.
    pub fn new(months: i64, seconds: Decimal) -> Result<Duration> {
        let limit = seconds_limit();
        if seconds > limit || seconds.checked_neg().is_some_and(|n| n > limit) {
            return Err(overflow());
        }
        if (months > 0 && seconds.signum() < 0) || (months < 0 && seconds.signum() > 0) {
            return Err(Error::new("FORG0001", "the month and second parts of a duration must have the same sign"));
        }
        Ok(Duration { months, seconds })
    }

    /// Total months.
    pub fn months(&self) -> i64 {
        self.months
    }

    /// Total seconds.
    pub fn seconds(&self) -> &Decimal {
        &self.seconds
    }

    /// -1, 0 or 1.
    pub fn signum(&self) -> i32 {
        if self.months != 0 { self.months.signum() as i32 } else { self.seconds.signum() }
    }

    /// Parses the lexical form for `t` (duration, yearMonthDuration or
    /// dayTimeDuration), whitespace already collapsed.
    pub fn parse(s: &str, t: AtomicType) -> Result<Duration> {
        let bad = || invalid(s, t);
        let (negative, body) = match s.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let body = body.strip_prefix('P').ok_or_else(bad)?;
        let (date_part, time_part) = match body.split_once('T') {
            Some((d, t)) => (d, Some(t)),
            None => (body, None),
        };
        if date_part.is_empty() && time_part.is_none() {
            return Err(bad());
        }
        if time_part.is_some_and(str::is_empty) {
            return Err(bad());
        }
        let mut months = Integer::ZERO;
        let mut seconds = Decimal::ZERO;
        let mut saw_date = false;
        let mut saw_time = false;
        // Date part: nY nM nD in this order.
        let mut rest = date_part;
        for (designator, unit) in [('Y', 12i128), ('M', 1), ('D', 0)] {
            if let Some(i) = rest.find(designator) {
                let digits = &rest[..i];
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(bad());
                }
                let n = Integer::parse(digits).map_err(|_| overflow())?;
                if unit == 0 {
                    let secs = Decimal::from_integer(&n).ok_or_else(overflow)?;
                    seconds = seconds
                        .checked_add(&secs.checked_mul(&Decimal::from_parts(86_400, 0)).ok_or_else(overflow)?)
                        .ok_or_else(overflow)?;
                    saw_time = true;
                } else {
                    months = months
                        .checked_add(&n.checked_mul(&Integer::from_i128(unit)).ok_or_else(overflow)?)
                        .ok_or_else(overflow)?;
                    saw_date = true;
                }
                rest = &rest[i + 1..];
            }
        }
        if !rest.is_empty() {
            return Err(bad());
        }
        if let Some(time) = time_part {
            let mut rest = time;
            for (designator, unit) in [('H', 3600i128), ('M', 60), ('S', 1)] {
                if let Some(i) = rest.find(designator) {
                    let text = &rest[..i];
                    let valid_number = if designator == 'S' {
                        !text.is_empty()
                            && !text.starts_with('.')
                            && !text.ends_with('.')
                            && text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                            && text.bytes().filter(|&b| b == b'.').count() <= 1
                    } else {
                        !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
                    };
                    if !valid_number {
                        return Err(bad());
                    }
                    let n = Decimal::parse(text).map_err(|_| overflow())?;
                    let part = n.checked_mul(&Decimal::from_parts(unit, 0)).ok_or_else(overflow)?;
                    seconds = seconds.checked_add(&part).ok_or_else(overflow)?;
                    saw_time = true;
                    rest = &rest[i + 1..];
                }
            }
            if !rest.is_empty() {
                return Err(bad());
            }
        }
        match t {
            AtomicType::YearMonthDuration if saw_time => return Err(bad()),
            AtomicType::DayTimeDuration if saw_date => return Err(bad()),
            _ => {}
        }
        let months = months.to_i64().ok_or_else(overflow)?;
        let (months, seconds) = if negative {
            (months.checked_neg().ok_or_else(overflow)?, seconds.checked_neg().ok_or_else(overflow)?)
        } else {
            (months, seconds)
        };
        Duration::new(months, seconds)
    }

    /// The canonical lexical form for `t`.
    pub fn format(&self, t: AtomicType) -> String {
        let negative = self.signum() < 0;
        let months = self.months.unsigned_abs();
        let seconds = if self.seconds.signum() < 0 {
            self.seconds.checked_neg().unwrap_or(Decimal::ZERO)
        } else {
            self.seconds.clone()
        };
        let mut out = String::new();
        if negative {
            out.push('-');
        }
        out.push('P');
        let (y, m) = (months / 12, months % 12);
        let whole = seconds.trunc_to_integer().to_i128().unwrap_or(0);
        let fraction = seconds.checked_sub(&Decimal::from_parts(whole, 0)).unwrap_or(Decimal::ZERO);
        let (d, rem) = (whole / 86_400, whole % 86_400);
        let (h, rem) = (rem / 3600, rem % 3600);
        let (mi, s) = (rem / 60, rem % 60);
        let has_time = h != 0 || mi != 0 || s != 0 || !fraction.is_zero();
        match t {
            AtomicType::YearMonthDuration => {
                if y != 0 {
                    let _ = write!(out, "{y}Y");
                }
                if m != 0 || y == 0 {
                    let _ = write!(out, "{m}M");
                }
                return out;
            }
            AtomicType::DayTimeDuration => {}
            _ => {
                if y != 0 {
                    let _ = write!(out, "{y}Y");
                }
                if m != 0 {
                    let _ = write!(out, "{m}M");
                }
            }
        }
        if d != 0 {
            let _ = write!(out, "{d}D");
        }
        if has_time {
            out.push('T');
            if h != 0 {
                let _ = write!(out, "{h}H");
            }
            if mi != 0 {
                let _ = write!(out, "{mi}M");
            }
            if s != 0 || !fraction.is_zero() {
                let secs = Decimal::from_parts(s, 0).checked_add(&fraction).unwrap_or(Decimal::ZERO);
                let _ = write!(out, "{secs}S");
            }
        }
        if out.ends_with('P') {
            out.push_str("T0S");
        }
        out
    }

    /// Projects onto a duration subtype (dropping the other part).
    pub fn project(&self, t: AtomicType) -> Duration {
        match t {
            AtomicType::YearMonthDuration => Duration { months: self.months, seconds: Decimal::ZERO },
            AtomicType::DayTimeDuration => Duration { months: 0, seconds: self.seconds.clone() },
            _ => self.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AtomicType as T;

    fn rt(s: &str, t: AtomicType) -> String {
        Duration::parse(s, t).unwrap().format(t)
    }

    #[test]
    fn round_trips() {
        assert_eq!(rt("P1Y2M3DT10H30M", T::Duration), "P1Y2M3DT10H30M");
        assert_eq!(rt("-P120D", T::Duration), "-P120D");
        assert_eq!(rt("PT0S", T::Duration), "PT0S");
        assert_eq!(rt("P0Y", T::Duration), "PT0S");
        assert_eq!(rt("P14M", T::YearMonthDuration), "P1Y2M");
        assert_eq!(rt("P0Y", T::YearMonthDuration), "P0M");
        assert_eq!(rt("PT36H", T::DayTimeDuration), "P1DT12H");
        assert_eq!(rt("PT1.50S", T::DayTimeDuration), "PT1.5S");
        assert_eq!(rt("PT0.0S", T::DayTimeDuration), "PT0S");
        assert_eq!(rt("P1DT0H", T::DayTimeDuration), "P1D");
    }

    #[test]
    fn invalid() {
        for (s, t) in [
            ("P", T::Duration),
            ("PT", T::Duration),
            ("P1Y1D2M", T::Duration),
            ("P-1Y", T::Duration),
            ("1Y", T::Duration),
            ("P1.5Y", T::Duration),
            ("PT1.S", T::Duration),
            ("PT.5S", T::Duration),
            ("P1D", T::YearMonthDuration),
            ("P1Y", T::DayTimeDuration),
            ("P1YT", T::Duration),
        ] {
            assert!(Duration::parse(s, t).unwrap_err().is("FORG0001"), "{s}");
        }
        assert!(Duration::parse("P768614336404564651Y", T::YearMonthDuration).unwrap_err().is("FODT0002"));
    }
}
