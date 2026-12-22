//! Date, time and Gregorian values (XSD 1.1 §3.3.7–3.3.14, F&O 3.1 §9).
//!
//! All nine types share the seven-property model of XSD 1.1 (D.2.1): year,
//! month, day, hour, minute, second and timezone offset. The atomic type
//! tag decides which properties are significant; insignificant ones hold
//! the reference values used for comparison (F&O §9.4.15–19), so that every
//! value has a position on a timeline.
//!
//! Years use astronomical numbering as in XSD 1.1: year 0 is 1 BCE.
//! **Implementation limit:** `|year| <= MAX_YEAR`; larger values raise
//! `FODT0001`.

use std::fmt::Write as _;

use super::{AtomicType, Decimal, Integer};
use crate::error::{Error, Result};

/// The largest supported absolute year (keeps timeline seconds in `i64`).
pub const MAX_YEAR: i64 = 200_000_000_000;

/// A date/time value; see the module documentation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DateTime {
    pub(crate) year: i64,
    pub(crate) month: u8,
    pub(crate) day: u8,
    pub(crate) hour: u8,
    pub(crate) minute: u8,
    /// Seconds in `[0, 60)`, exact.
    pub(crate) second: Decimal,
    /// Timezone offset in minutes, if present.
    pub(crate) timezone: Option<i16>,
}

fn invalid(s: &str, t: AtomicType) -> Error {
    Error::new("FORG0001", format!("'{s}' is not a valid lexical form of xs:{}", t.local_name()))
}

fn overflow() -> Error {
    Error::new("FODT0001", "date/time value out of the supported range")
}

/// Whether `year` (astronomical) is a leap year in the proleptic Gregorian calendar.
pub fn is_leap(year: i64) -> bool {
    year.rem_euclid(4) == 0 && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0)
}

/// Days in a month.
pub fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 (H. Hinnant's `days_from_civil`).
pub fn days_from_civil(year: i64, month: u8, day: u8) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day number (inverse of [`days_from_civil`]).
pub fn civil_from_days(z: i64) -> (i64, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// A small cursor for lexical parsing.
struct Lex<'a> {
    s: &'a [u8],
    pos: usize,
    /// Accept out-of-range years (as 0) to check the lexical form only.
    lenient_years: bool,
}

impl Lex<'_> {
    fn eat(&mut self, c: u8) -> bool {
        if self.s.get(self.pos) == Some(&c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// Exactly `n` digits.
    fn digits(&mut self, n: usize) -> Option<u32> {
        let slice = self.s.get(self.pos..self.pos + n)?;
        if !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.pos += n;
        Some(slice.iter().fold(0, |acc, b| acc * 10 + u32::from(b - b'0')))
    }

    /// An XSD year: optional '-', at least 4 digits, no leading zero beyond 4.
    fn year(&mut self) -> Option<std::result::Result<i64, ()>> {
        let negative = self.eat(b'-');
        let start = self.pos;
        while self.s.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        let digits = std::str::from_utf8(&self.s[start..self.pos]).ok()?;
        if digits.len() < 4 || (digits.len() > 4 && digits.starts_with('0')) {
            return None;
        }
        let value: Option<i64> = digits.parse().ok().filter(|y: &i64| *y <= MAX_YEAR);
        if value.is_none() && self.lenient_years {
            return Some(Ok(0));
        }
        Some(match value {
            Some(y) => Ok(if negative { -y } else { y }),
            None => Err(()),
        })
    }

    fn at_end(&self) -> bool {
        self.pos == self.s.len()
    }

    /// Optional timezone: `Z` or `(+|-)hh:mm` with |offset| <= 14:00.
    fn timezone(&mut self) -> Option<Option<i16>> {
        if self.at_end() {
            return Some(None);
        }
        if self.eat(b'Z') {
            return Some(Some(0));
        }
        let sign = if self.eat(b'+') {
            1
        } else if self.eat(b'-') {
            -1
        } else {
            return None;
        };
        let h = self.digits(2)?;
        if !self.eat(b':') {
            return None;
        }
        let m = self.digits(2)?;
        if m > 59 || h > 14 || (h == 14 && m > 0) {
            return None;
        }
        Some(Some(sign * (h * 60 + m) as i16))
    }

    /// `hh:mm:ss(.s+)?`, returning (hour, minute, seconds).
    fn time_of_day(&mut self) -> Option<(u8, u8, Decimal)> {
        let h = self.digits(2)?;
        if !self.eat(b':') {
            return None;
        }
        let m = self.digits(2)?;
        if !self.eat(b':') {
            return None;
        }
        let start = self.pos;
        self.digits(2)?;
        if self.eat(b'.') {
            let frac_start = self.pos;
            while self.s.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return None;
            }
        }
        let text = std::str::from_utf8(&self.s[start..self.pos]).ok()?;
        let seconds = Decimal::parse(text).ok()?;
        if m > 59 || seconds >= Decimal::from_parts(60, 0) {
            return None;
        }
        // 24:00:00 is allowed only with zero minutes and seconds.
        if h > 24 || (h == 24 && (m != 0 || !seconds.is_zero())) {
            return None;
        }
        Some((h as u8, m as u8, seconds))
    }
}

impl DateTime {
    fn new(year: i64, month: u8, day: u8, hour: u8, minute: u8, second: Decimal, timezone: Option<i16>) -> Self {
        Self { year, month, day, hour, minute, second, timezone }
    }

    /// Parses the lexical form of `t` (one of the nine date/time types),
    /// whitespace already collapsed.
    pub fn parse(s: &str, t: AtomicType) -> Result<DateTime> {
        let mut lex = Lex { s: s.as_bytes(), pos: 0, lenient_years: false };
        let parsed = Self::parse_inner(&mut lex, t);
        match parsed {
            Some(Ok(v)) if lex.at_end() => Ok(v),
            Some(Err(())) => {
                // The year is out of range: report an overflow only if the
                // rest of the lexical form is valid.
                let mut check = Lex { s: s.as_bytes(), pos: 0, lenient_years: true };
                match Self::parse_inner(&mut check, t) {
                    Some(Ok(_)) if check.at_end() => Err(overflow()),
                    _ => Err(invalid(s, t)),
                }
            }
            _ => Err(invalid(s, t)),
        }
    }

    fn date_part(lex: &mut Lex<'_>) -> Option<std::result::Result<(i64, u8, u8), ()>> {
        let year = match lex.year()? {
            Ok(y) => y,
            Err(()) => return Some(Err(())),
        };
        if !lex.eat(b'-') {
            return None;
        }
        let month = lex.digits(2)? as u8;
        if !lex.eat(b'-') {
            return None;
        }
        let day = lex.digits(2)? as u8;
        if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
            return None;
        }
        Some(Ok((year, month, day)))
    }

    fn parse_inner(lex: &mut Lex<'_>, t: AtomicType) -> Option<std::result::Result<DateTime, ()>> {
        let zero = Decimal::ZERO;
        let value = match t {
            AtomicType::DateTime | AtomicType::DateTimeStamp => {
                let (y, mo, d) = match Self::date_part(lex)? {
                    Ok(v) => v,
                    Err(()) => return Some(Err(())),
                };
                if !lex.eat(b'T') {
                    return None;
                }
                let (h, mi, s) = lex.time_of_day()?;
                let tz = lex.timezone()?;
                if t == AtomicType::DateTimeStamp && tz.is_none() {
                    return None;
                }
                let v = DateTime::new(y, mo, d, h, mi, s, tz);
                return Some(if h == 24 { v.normalize_midnight() } else { Ok(v) });
            }
            AtomicType::Date => {
                let (y, mo, d) = match Self::date_part(lex)? {
                    Ok(v) => v,
                    Err(()) => return Some(Err(())),
                };
                DateTime::new(y, mo, d, 0, 0, zero, lex.timezone()?)
            }
            AtomicType::Time => {
                let (h, mi, s) = lex.time_of_day()?;
                DateTime::new(1972, 12, 31, if h == 24 { 0 } else { h }, mi, s, lex.timezone()?)
            }
            AtomicType::GYearMonth => {
                let y = match lex.year()? {
                    Ok(y) => y,
                    Err(()) => return Some(Err(())),
                };
                if !lex.eat(b'-') {
                    return None;
                }
                let mo = lex.digits(2)? as u8;
                if !(1..=12).contains(&mo) {
                    return None;
                }
                DateTime::new(y, mo, 1, 0, 0, zero, lex.timezone()?)
            }
            AtomicType::GYear => {
                let y = match lex.year()? {
                    Ok(y) => y,
                    Err(()) => return Some(Err(())),
                };
                DateTime::new(y, 1, 1, 0, 0, zero, lex.timezone()?)
            }
            AtomicType::GMonthDay => {
                if !(lex.eat(b'-') && lex.eat(b'-')) {
                    return None;
                }
                let mo = lex.digits(2)? as u8;
                if !lex.eat(b'-') {
                    return None;
                }
                let d = lex.digits(2)? as u8;
                // February 29 is valid (a leap reference year is used).
                if !(1..=12).contains(&mo) || d < 1 || d > days_in_month(2000, mo) {
                    return None;
                }
                DateTime::new(1972, mo, d, 0, 0, zero, lex.timezone()?)
            }
            AtomicType::GDay => {
                if !(lex.eat(b'-') && lex.eat(b'-') && lex.eat(b'-')) {
                    return None;
                }
                let d = lex.digits(2)? as u8;
                if !(1..=31).contains(&d) {
                    return None;
                }
                DateTime::new(1972, 12, d, 0, 0, zero, lex.timezone()?)
            }
            AtomicType::GMonth => {
                if !(lex.eat(b'-') && lex.eat(b'-')) {
                    return None;
                }
                let mo = lex.digits(2)? as u8;
                if !(1..=12).contains(&mo) {
                    return None;
                }
                DateTime::new(1972, mo, 1, 0, 0, zero, lex.timezone()?)
            }
            _ => return None,
        };
        Some(Ok(value))
    }

    /// `24:00:00` denotes the first instant of the following day.
    fn normalize_midnight(mut self) -> std::result::Result<DateTime, ()> {
        let days = days_from_civil(self.year, self.month, self.day) + 1;
        let (y, m, d) = civil_from_days(days);
        if y.abs() > MAX_YEAR {
            return Err(());
        }
        self.year = y;
        self.month = m;
        self.day = d;
        self.hour = 0;
        Ok(self)
    }

    /// The canonical lexical form for type `t` (F&O §19.1.2.2, XSD 1.1).
    pub fn format(&self, t: AtomicType) -> String {
        let mut out = String::new();
        let year = |out: &mut String| {
            if self.year < 0 {
                out.push('-');
            }
            let _ = write!(out, "{:04}", self.year.unsigned_abs());
        };
        let time = |out: &mut String| {
            let _ = write!(out, "{:02}:{:02}:", self.hour, self.minute);
            let s = self.second.to_string();
            if self.second < Decimal::from_parts(10, 0) {
                out.push('0');
            }
            out.push_str(&s);
        };
        match t {
            AtomicType::DateTime | AtomicType::DateTimeStamp => {
                year(&mut out);
                let _ = write!(out, "-{:02}-{:02}T", self.month, self.day);
                time(&mut out);
            }
            AtomicType::Date => {
                year(&mut out);
                let _ = write!(out, "-{:02}-{:02}", self.month, self.day);
            }
            AtomicType::Time => time(&mut out),
            AtomicType::GYearMonth => {
                year(&mut out);
                let _ = write!(out, "-{:02}", self.month);
            }
            AtomicType::GYear => year(&mut out),
            AtomicType::GMonthDay => {
                let _ = write!(out, "--{:02}-{:02}", self.month, self.day);
            }
            AtomicType::GDay => {
                let _ = write!(out, "---{:02}", self.day);
            }
            AtomicType::GMonth => {
                let _ = write!(out, "--{:02}", self.month);
            }
            _ => {}
        }
        if let Some(tz) = self.timezone {
            out.push_str(&format_timezone(tz));
        }
        out
    }

    /// The year (astronomical numbering).
    pub fn year(&self) -> i64 {
        self.year
    }
    /// The month (1–12).
    pub fn month(&self) -> u8 {
        self.month
    }
    /// The day of the month.
    pub fn day(&self) -> u8 {
        self.day
    }
    /// The hour (0–23).
    pub fn hour(&self) -> u8 {
        self.hour
    }
    /// The minute.
    pub fn minute(&self) -> u8 {
        self.minute
    }
    /// The seconds, including fractional seconds.
    pub fn second(&self) -> &Decimal {
        &self.second
    }
    /// The timezone offset in minutes.
    pub fn timezone(&self) -> Option<i16> {
        self.timezone
    }

    /// Local seconds since 1970-01-01T00:00:00 (ignoring the timezone).
    pub(crate) fn local_seconds(&self) -> Decimal {
        let days = days_from_civil(self.year, self.month, self.day);
        let whole = i128::from(days) * 86_400 + i128::from(self.hour) * 3600 + i128::from(self.minute) * 60;
        Decimal::from_parts(whole, 0).checked_add(&self.second).unwrap_or(Decimal::ZERO)
    }

    /// Seconds on the UTC timeline; values without a timezone use
    /// `implicit_timezone` (minutes).
    pub fn timeline(&self, implicit_timezone: i16) -> Decimal {
        let tz = self.timezone.unwrap_or(implicit_timezone);
        let offset = Decimal::from_parts(i128::from(tz) * 60, 0);
        self.local_seconds().checked_sub(&offset).unwrap_or(Decimal::ZERO)
    }

    /// Rebuilds a value from local seconds since the epoch and a timezone.
    pub(crate) fn from_local_seconds(seconds: &Decimal, timezone: Option<i16>) -> Result<DateTime> {
        let day_seconds = Decimal::from_parts(86_400, 0);
        let days = floor_div(seconds, &day_seconds)?;
        let remainder = seconds
            .checked_sub(
                &Decimal::from_integer(&days)
                    .unwrap_or(Decimal::ZERO)
                    .checked_mul(&day_seconds)
                    .ok_or_else(overflow)?,
            )
            .ok_or_else(overflow)?;
        let days = days.to_i64().ok_or_else(overflow)?;
        let whole = remainder.trunc_to_integer().to_i64().unwrap_or(0);
        let fraction = remainder.checked_sub(&Decimal::from_parts(i128::from(whole), 0)).unwrap_or(Decimal::ZERO);
        let (y, mo, d) = civil_from_days(days);
        if y.abs() > MAX_YEAR {
            return Err(overflow());
        }
        let second = Decimal::from_parts(i128::from(whole % 60), 0).checked_add(&fraction).unwrap_or(Decimal::ZERO);
        Ok(DateTime::new(y, mo, d, (whole / 3600) as u8, ((whole / 60) % 60) as u8, second, timezone))
    }

    /// The dateTime for `utc_seconds` since 1970-01-01T00:00:00Z, expressed
    /// in `timezone` (minutes).
    pub fn from_unix_seconds(utc_seconds: &Decimal, timezone: i16) -> Result<DateTime> {
        let local = utc_seconds.checked_add(&Decimal::from_parts(i128::from(timezone) * 60, 0)).ok_or_else(overflow)?;
        DateTime::from_local_seconds(&local, Some(timezone))
    }

    /// Adds a number of months (F&O §9.7 via XSD 1.1 Appendix E), pinning
    /// the day to the end of the resulting month.
    pub(crate) fn add_months(&self, months: i64) -> Result<DateTime> {
        let total = i128::from(self.year) * 12 + i128::from(self.month) - 1 + i128::from(months);
        let year = i64::try_from(total.div_euclid(12)).map_err(|_| overflow())?;
        if year.abs() > MAX_YEAR {
            return Err(overflow());
        }
        let month = (total.rem_euclid(12) + 1) as u8;
        let day = self.day.min(days_in_month(year, month));
        Ok(DateTime { year, month, day, ..self.clone() })
    }

    /// Adds seconds to the local time, keeping the timezone.
    pub(crate) fn add_seconds(&self, seconds: &Decimal) -> Result<DateTime> {
        let local = self.local_seconds().checked_add(seconds).ok_or_else(overflow)?;
        DateTime::from_local_seconds(&local, self.timezone)
    }

    /// The same instant expressed in `timezone`, or the local fields with
    /// the timezone removed (`None`) or attached (when absent).
    pub(crate) fn adjust_timezone(&self, timezone: Option<i16>, implicit_timezone: i16) -> Result<DateTime> {
        match (self.timezone, timezone) {
            (_, None) => Ok(DateTime { timezone: None, ..self.clone() }),
            (None, Some(tz)) => Ok(DateTime { timezone: Some(tz), ..self.clone() }),
            (Some(_), Some(tz)) => {
                let utc = self.timeline(implicit_timezone);
                let local = utc.checked_add(&Decimal::from_parts(i128::from(tz) * 60, 0)).ok_or_else(overflow)?;
                DateTime::from_local_seconds(&local, Some(tz))
            }
        }
    }

    /// Adds seconds to the local time, keeping the timezone.
    pub fn add_seconds_public(&self, seconds: &Decimal) -> Result<DateTime> {
        self.add_seconds(seconds)
    }

    /// The same instant in `timezone`, or the local value with the timezone
    /// removed (`None`) or attached (when the value has none), as used by
    /// the `adjust-*-to-timezone` functions.
    pub fn adjust_timezone_public(&self, timezone: Option<i16>, implicit_timezone: i16) -> Result<DateTime> {
        self.adjust_timezone(timezone, implicit_timezone)
    }

    /// Builds a date/time value from components (used by `fn:dateTime`
    /// and casts); validates the date.
    pub fn from_parts(
        year: i64,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: Decimal,
        timezone: Option<i16>,
    ) -> Result<DateTime> {
        if year.abs() > MAX_YEAR {
            return Err(overflow());
        }
        Ok(DateTime::new(year, month, day, hour, minute, second, timezone))
    }

    /// Projects onto type `t`, resetting insignificant properties to the
    /// reference values (used by casts such as dateTime → gYear).
    pub fn project(&self, t: AtomicType) -> DateTime {
        let z = Decimal::ZERO;
        let tz = self.timezone;
        match t {
            AtomicType::Date => DateTime::new(self.year, self.month, self.day, 0, 0, z, tz),
            AtomicType::Time => DateTime::new(1972, 12, 31, self.hour, self.minute, self.second.clone(), tz),
            AtomicType::GYearMonth => DateTime::new(self.year, self.month, 1, 0, 0, z, tz),
            AtomicType::GYear => DateTime::new(self.year, 1, 1, 0, 0, z, tz),
            AtomicType::GMonthDay => DateTime::new(1972, self.month, self.day, 0, 0, z, tz),
            AtomicType::GDay => DateTime::new(1972, 12, self.day, 0, 0, z, tz),
            AtomicType::GMonth => DateTime::new(1972, self.month, 1, 0, 0, z, tz),
            _ => self.clone(),
        }
    }
}

/// Floor division of decimals, returning an integer.
fn floor_div(a: &Decimal, b: &Decimal) -> Result<Integer> {
    // Not with `checked_div`, whose result is rounded.
    let quotient = a.checked_idiv(b).ok_or_else(overflow)?;
    let rest = a.checked_rem(b).ok_or_else(overflow)?;
    let is_above = !rest.is_zero() && (rest.signum() < 0) != (b.signum() < 0);
    if is_above { quotient.checked_sub(&Integer::ONE).ok_or_else(overflow) } else { Ok(quotient) }
}

/// `Z`, `+hh:mm` or `-hh:mm`.
pub fn format_timezone(minutes: i16) -> String {
    if minutes == 0 {
        return "Z".to_owned();
    }
    let sign = if minutes < 0 { '-' } else { '+' };
    let m = minutes.unsigned_abs();
    format!("{sign}{:02}:{:02}", m / 60, m % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use AtomicType as T;

    fn rt(s: &str, t: AtomicType) -> String {
        DateTime::parse(s, t).unwrap().format(t)
    }

    #[test]
    fn calendar() {
        for days in [-1_000_000, -719_468, -1, 0, 1, 10_957, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert!(is_leap(2000) && !is_leap(1900) && is_leap(0) && is_leap(-4));
    }

    #[test]
    fn lexical_round_trips() {
        assert_eq!(rt("2002-10-09T11:00:00Z", T::DateTime), "2002-10-09T11:00:00Z");
        assert_eq!(rt("2002-10-09T11:00:00.500+05:30", T::DateTime), "2002-10-09T11:00:00.5+05:30");
        assert_eq!(rt("2002-12-31T24:00:00", T::DateTime), "2003-01-01T00:00:00");
        assert_eq!(rt("-0044-03-15", T::Date), "-0044-03-15");
        assert_eq!(rt("12345-01-01", T::Date), "12345-01-01");
        assert_eq!(rt("24:00:00", T::Time), "00:00:00");
        assert_eq!(rt("13:20:00.000-00:00", T::Time), "13:20:00Z");
        assert_eq!(rt("2001-02", T::GYearMonth), "2001-02");
        assert_eq!(rt("--02-29", T::GMonthDay), "--02-29");
        assert_eq!(rt("---05Z", T::GDay), "---05Z");
        assert_eq!(rt("--11", T::GMonth), "--11");
        assert_eq!(rt("0000", T::GYear), "0000");
    }

    #[test]
    fn invalid_forms() {
        for (s, t) in [
            ("2001-02-29", T::Date),
            ("2001-13-01", T::Date),
            ("01-01-01", T::Date),
            ("02001-01-01", T::Date),
            ("2001-01-01T25:00:00", T::DateTime),
            ("2001-01-01T24:00:01", T::DateTime),
            ("2001-01-01T10:00:00+15:00", T::DateTime),
            ("2001-01-01T10:00:00", T::DateTimeStamp),
            ("10:00", T::Time),
            ("10:00:00.", T::Time),
            ("--02-30", T::GMonthDay),
            ("---32", T::GDay),
        ] {
            assert!(DateTime::parse(s, t).unwrap_err().is("FORG0001"), "{s}");
        }
        assert!(DateTime::parse("25252734927766554-12-31", T::Date).unwrap_err().is("FODT0001"));
        assert!(DateTime::parse("99999999999999999999999999999-XX", T::GYearMonth).unwrap_err().is("FORG0001"));
    }

    #[test]
    fn arithmetic_helpers() {
        let d = DateTime::parse("2000-01-31", T::Date).unwrap();
        assert_eq!(d.add_months(1).unwrap().format(T::Date), "2000-02-29");
        assert_eq!(d.add_months(-13).unwrap().format(T::Date), "1998-12-31");
        let dt = DateTime::parse("2000-12-31T23:30:00Z", T::DateTime).unwrap();
        assert_eq!(dt.add_seconds(&Decimal::from_parts(3600, 0)).unwrap().format(T::DateTime), "2001-01-01T00:30:00Z");
        let adj = dt.adjust_timezone(Some(-300), 0).unwrap();
        assert_eq!(adj.format(T::DateTime), "2000-12-31T18:30:00-05:00");
        assert_eq!(adj.timeline(0), dt.timeline(0));
        let neg = DateTime::parse("1969-12-31T23:59:59.5", T::DateTime).unwrap();
        assert_eq!(DateTime::from_local_seconds(&neg.local_seconds(), None).unwrap(), neg);
    }
}
