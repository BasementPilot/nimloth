//! Functions on durations, dates and times (F&O 3.1 §8.5, §9.3, §9.5, §9.6)
//! and the context functions for the current date/time (§16.3).

use std::sync::Arc;

use nimloth_xdm::atomic::{DateTime, Duration};
use nimloth_xdm::{AtomicType, AtomicValue, Decimal, Error, Integer, Result, Sequence};

use super::Registrar;
use super::util::opt_atomic;
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("dateTime", &["xs:date?", "xs:time?"], "xs:dateTime?", fn_date_time);

    for (name, kind, component) in [
        ("year-from-dateTime", "xs:dateTime?", Component::Year),
        ("month-from-dateTime", "xs:dateTime?", Component::Month),
        ("day-from-dateTime", "xs:dateTime?", Component::Day),
        ("hours-from-dateTime", "xs:dateTime?", Component::Hours),
        ("minutes-from-dateTime", "xs:dateTime?", Component::Minutes),
        ("seconds-from-dateTime", "xs:dateTime?", Component::Seconds),
        ("timezone-from-dateTime", "xs:dateTime?", Component::Timezone),
        ("year-from-date", "xs:date?", Component::Year),
        ("month-from-date", "xs:date?", Component::Month),
        ("day-from-date", "xs:date?", Component::Day),
        ("timezone-from-date", "xs:date?", Component::Timezone),
        ("hours-from-time", "xs:time?", Component::Hours),
        ("minutes-from-time", "xs:time?", Component::Minutes),
        ("seconds-from-time", "xs:time?", Component::Seconds),
        ("timezone-from-time", "xs:time?", Component::Timezone),
    ] {
        let result = match component {
            Component::Seconds => "xs:decimal?",
            Component::Timezone => "xs:dayTimeDuration?",
            _ => "xs:integer?",
        };
        let f: crate::NativeFunction = match component {
            Component::Year => |_, a| component_of(&a[0], Component::Year),
            Component::Month => |_, a| component_of(&a[0], Component::Month),
            Component::Day => |_, a| component_of(&a[0], Component::Day),
            Component::Hours => |_, a| component_of(&a[0], Component::Hours),
            Component::Minutes => |_, a| component_of(&a[0], Component::Minutes),
            Component::Seconds => |_, a| component_of(&a[0], Component::Seconds),
            Component::Timezone => |_, a| component_of(&a[0], Component::Timezone),
        };
        r.add(name, &[kind], result, f);
    }

    r.add("years-from-duration", &["xs:duration?"], "xs:integer?", |_, a| duration_part(&a[0], DurationPart::Years));
    r.add("months-from-duration", &["xs:duration?"], "xs:integer?", |_, a| duration_part(&a[0], DurationPart::Months));
    r.add("days-from-duration", &["xs:duration?"], "xs:integer?", |_, a| duration_part(&a[0], DurationPart::Days));
    r.add("hours-from-duration", &["xs:duration?"], "xs:integer?", |_, a| duration_part(&a[0], DurationPart::Hours));
    r.add("minutes-from-duration", &["xs:duration?"], "xs:integer?", |_, a| {
        duration_part(&a[0], DurationPart::Minutes)
    });
    r.add("seconds-from-duration", &["xs:duration?"], "xs:decimal?", |_, a| {
        duration_part(&a[0], DurationPart::Seconds)
    });

    for (name, kind, t) in [
        ("adjust-dateTime-to-timezone", "xs:dateTime?", AtomicType::DateTime),
        ("adjust-date-to-timezone", "xs:date?", AtomicType::Date),
        ("adjust-time-to-timezone", "xs:time?", AtomicType::Time),
    ] {
        let (one, two): (crate::NativeFunction, crate::NativeFunction) = match t {
            AtomicType::DateTime => (
                |c, a| adjust(c, &a[0], None, AtomicType::DateTime),
                |c, a| adjust(c, &a[0], Some(&a[1]), AtomicType::DateTime),
            ),
            AtomicType::Date => (
                |c, a| adjust(c, &a[0], None, AtomicType::Date),
                |c, a| adjust(c, &a[0], Some(&a[1]), AtomicType::Date),
            ),
            _ => (
                |c, a| adjust(c, &a[0], None, AtomicType::Time),
                |c, a| adjust(c, &a[0], Some(&a[1]), AtomicType::Time),
            ),
        };
        r.add_context(name, &[kind], kind, one);
        r.add(name, &[kind, "xs:dayTimeDuration?"], kind, two);
    }

    r.add_context("current-dateTime", &[], "xs:dateTimeStamp", |c, _| {
        Ok(Sequence::from(AtomicValue::DateTime(Arc::new(c.clock().now()?.clone()), AtomicType::DateTimeStamp)))
    });
    r.add_context("current-date", &[], "xs:date", |c, _| {
        Ok(Sequence::from(AtomicValue::DateTime(
            Arc::new(c.clock().now()?.project(AtomicType::Date)),
            AtomicType::Date,
        )))
    });
    r.add_context("current-time", &[], "xs:time", |c, _| {
        Ok(Sequence::from(AtomicValue::DateTime(
            Arc::new(c.clock().now()?.project(AtomicType::Time)),
            AtomicType::Time,
        )))
    });
    r.add_context("implicit-timezone", &[], "xs:dayTimeDuration", |c, _| Ok(timezone_duration(c.implicit_timezone())));
}

#[derive(Clone, Copy)]
enum Component {
    Year,
    Month,
    Day,
    Hours,
    Minutes,
    Seconds,
    Timezone,
}

fn timezone_duration(minutes: i16) -> Sequence {
    let d = Duration::new(0, Decimal::from_parts(i128::from(minutes) * 60, 0)).unwrap_or_else(|_| Duration::zero());
    Sequence::from(AtomicValue::Duration(Arc::new(d), AtomicType::DayTimeDuration))
}

fn component_of(arg: &Sequence, component: Component) -> Result<Sequence> {
    let Some(AtomicValue::DateTime(d, _)) = opt_atomic(arg) else {
        return Ok(Sequence::empty());
    };
    Ok(match component {
        Component::Year => Sequence::from(AtomicValue::integer(Integer::from(d.year()))),
        Component::Month => Sequence::from(AtomicValue::integer(Integer::from(d.month()))),
        Component::Day => Sequence::from(AtomicValue::integer(Integer::from(d.day()))),
        Component::Hours => Sequence::from(AtomicValue::integer(Integer::from(d.hour()))),
        Component::Minutes => Sequence::from(AtomicValue::integer(Integer::from(d.minute()))),
        Component::Seconds => Sequence::from(AtomicValue::Decimal(d.second().clone())),
        Component::Timezone => match d.timezone() {
            Some(tz) => timezone_duration(tz),
            None => Sequence::empty(),
        },
    })
}

#[derive(Clone, Copy)]
enum DurationPart {
    Years,
    Months,
    Days,
    Hours,
    Minutes,
    Seconds,
}

/// Components of a duration (F&O §8.5): each has the sign of the duration.
fn duration_part(arg: &Sequence, part: DurationPart) -> Result<Sequence> {
    let Some(AtomicValue::Duration(d, _)) = opt_atomic(arg) else {
        return Ok(Sequence::empty());
    };
    let months = d.months();
    let seconds = d.seconds();
    let whole = seconds.trunc_to_integer().to_i128().unwrap_or(0);
    let int = |v: i128| Sequence::from(AtomicValue::integer(Integer::from_i128(v)));
    Ok(match part {
        DurationPart::Years => int(i128::from(months / 12)),
        DurationPart::Months => int(i128::from(months % 12)),
        DurationPart::Days => int(whole / 86_400),
        DurationPart::Hours => int(whole % 86_400 / 3600),
        DurationPart::Minutes => int(whole % 3600 / 60),
        DurationPart::Seconds => {
            let rem = Decimal::from_parts(whole - whole % 60, 0);
            Sequence::from(AtomicValue::Decimal(seconds.checked_sub(&rem).unwrap_or(Decimal::ZERO)))
        }
    })
}

/// `fn:dateTime` (§9.3.1): combines a date and a time; their timezones must
/// agree when both are present.
fn fn_date_time(_: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let (Some(AtomicValue::DateTime(date, _)), Some(AtomicValue::DateTime(time, _))) =
        (opt_atomic(&a[0]), opt_atomic(&a[1]))
    else {
        return Ok(Sequence::empty());
    };
    let timezone = match (date.timezone(), time.timezone()) {
        (Some(x), Some(y)) if x != y => {
            return Err(Error::new("FORG0008", "the date and time arguments have different timezones"));
        }
        (x, y) => x.or(y),
    };
    let value = DateTime::from_parts(
        date.year(),
        date.month(),
        date.day(),
        time.hour(),
        time.minute(),
        time.second().clone(),
        timezone,
    )?;
    Ok(Sequence::from(AtomicValue::DateTime(Arc::new(value), AtomicType::DateTime)))
}

/// The `adjust-*-to-timezone` functions (§9.6). Without a second argument
/// the implicit timezone is used; an empty second argument removes the
/// timezone.
fn adjust(
    ctx: &mut dyn FunctionContext,
    arg: &Sequence,
    timezone: Option<&Sequence>,
    t: AtomicType,
) -> Result<Sequence> {
    let Some(AtomicValue::DateTime(d, actual)) = opt_atomic(arg) else {
        return Ok(Sequence::empty());
    };
    let implicit = ctx.implicit_timezone();
    let target = match timezone {
        None => Some(implicit),
        Some(s) => match opt_atomic(s) {
            None => None,
            Some(AtomicValue::Duration(tz, _)) => Some(timezone_minutes(tz)?),
            Some(_) => return Err(Error::new("XPTY0004", "the timezone must be an xs:dayTimeDuration")),
        },
    };
    let adjusted = d.adjust_timezone_public(target, implicit)?;
    let result_type = if t == AtomicType::DateTime { *actual } else { t };
    let result_type =
        if result_type == AtomicType::DateTimeStamp && target.is_none() { AtomicType::DateTime } else { result_type };
    Ok(Sequence::from(AtomicValue::DateTime(Arc::new(adjusted.project(t)), result_type)))
}

/// A timezone duration in whole minutes within ±14 hours (else FODT0003).
fn timezone_minutes(d: &Duration) -> Result<i16> {
    let seconds = d.seconds();
    let invalid =
        || Error::new("FODT0003", format!("invalid timezone value {}", d.format(AtomicType::DayTimeDuration)));
    if !seconds.is_integral() {
        return Err(invalid());
    }
    let s = seconds.trunc_to_integer().to_i64().ok_or_else(invalid)?;
    if s % 60 != 0 || s.abs() > 14 * 3600 {
        return Err(invalid());
    }
    Ok((s / 60) as i16)
}

/// `fn:parse-ietf-date` (F&O 3.1 §9.9.1): parses the date formats of
/// RFC 1123/2822 and C `asctime`, following the grammar in the
/// specification; names are case-insensitive.
pub(super) fn register_parse_ietf_date(r: &mut Registrar<'_>) {
    r.add("parse-ietf-date", &["xs:string?"], "xs:dateTime?", |_, a| {
        let Some(AtomicValue::String(s, _)) = opt_atomic(&a[0]) else {
            return Ok(Sequence::empty());
        };
        let value = IetfParser { s: s.as_bytes(), pos: 0 }
            .parse()
            .ok_or_else(|| Error::new("FORG0010", format!("'{s}' is not a valid IETF date")))??;
        Ok(Sequence::from(AtomicValue::DateTime(Arc::new(value), AtomicType::DateTime)))
    });
}

const DAY_NAMES: &[&str] = &[
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "mon",
    "tue",
    "wed",
    "thu",
    "fri",
    "sat",
    "sun",
];
const MONTH_NAMES: &[&str] = &["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const ZONE_NAMES: &[(&str, i16)] = &[
    ("utc", 0),
    ("ut", 0),
    ("gmt", 0),
    ("est", -300),
    ("edt", -240),
    ("cst", -360),
    ("cdt", -300),
    ("mst", -420),
    ("mdt", -360),
    ("pst", -480),
    ("pdt", -420),
];

struct IetfParser<'a> {
    s: &'a [u8],
    pos: usize,
}

struct Clock {
    hours: u32,
    minutes: u32,
    seconds: Decimal,
    timezone: i16,
}

impl IetfParser<'_> {
    fn space(&mut self) -> bool {
        let start = self.pos;
        while self.s.get(self.pos).is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
        self.pos > start
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.s.get(self.pos) == Some(&c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    /// Consumes the longest name from `names` (case-insensitive); returns
    /// its index.
    fn name(&mut self, names: &[&str]) -> Option<usize> {
        let rest = &self.s[self.pos..];
        let (index, len) = names
            .iter()
            .enumerate()
            .filter(|(_, n)| rest.len() >= n.len() && rest[..n.len()].eq_ignore_ascii_case(n.as_bytes()))
            .map(|(i, n)| (i, n.len()))
            .max_by_key(|(_, len)| *len)?;
        // A name must not run into further letters.
        if rest.get(len).is_some_and(u8::is_ascii_alphabetic) {
            return None;
        }
        self.pos += len;
        Some(index)
    }

    /// Between `min` and `max` digits.
    fn digits(&mut self, min: usize, max: usize) -> Option<(u32, usize)> {
        let start = self.pos;
        while self.pos - start < max && self.s.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        let n = self.pos - start;
        if n < min {
            self.pos = start;
            return None;
        }
        let text = std::str::from_utf8(&self.s[start..self.pos]).ok()?;
        Some((text.parse().ok()?, n))
    }

    /// `dsep ::= S | (S? "-" S?)`
    fn date_separator(&mut self) -> bool {
        let had_space = self.space();
        if self.eat(b'-') {
            self.space();
            true
        } else {
            had_space
        }
    }

    /// Returns `None` for a grammar mismatch and `Some(Err)` for a valid
    /// form with an invalid date or time.
    fn parse(mut self) -> Option<Result<DateTime>> {
        self.space();
        let save = self.pos;
        if self.name(DAY_NAMES).is_some() {
            self.eat(b',');
            if !self.space() {
                return None;
            }
        } else {
            self.pos = save;
        }
        let (day, month, year, clock);
        if self.s.get(self.pos).is_some_and(u8::is_ascii_digit) {
            // datespec S time
            day = self.digits(1, 2)?.0;
            if !self.date_separator() {
                return None;
            }
            month = self.name(MONTH_NAMES)? as u32 + 1;
            if !self.date_separator() {
                return None;
            }
            year = self.year()?;
            if !self.space() {
                return None;
            }
            clock = self.time()?;
        } else {
            // asctime ::= monthname dsep daynum S time S year
            month = self.name(MONTH_NAMES)? as u32 + 1;
            if !self.date_separator() {
                return None;
            }
            day = self.digits(1, 2)?.0;
            if !self.space() {
                return None;
            }
            clock = self.time()?;
            if !self.space() {
                return None;
            }
            year = self.year()?;
        }
        self.space();
        if self.pos != self.s.len() {
            return None;
        }
        Some(build(year, month, day, clock))
    }

    /// `year ::= digit digit (digit digit)?`; two digits mean 19xx.
    fn year(&mut self) -> Option<i64> {
        let (y, n) = self.digits(2, 4)?;
        match n {
            2 => Some(1900 + i64::from(y)),
            4 => Some(i64::from(y)),
            _ => None,
        }
    }

    /// `time ::= hours ":" minutes (":" seconds)? (S? timezone)?`
    fn time(&mut self) -> Option<Clock> {
        let hours = self.digits(1, 2)?.0;
        if !self.eat(b':') {
            return None;
        }
        let minutes = self.digits(2, 2)?.0;
        let mut seconds = Decimal::ZERO;
        if self.eat(b':') {
            let start = self.pos;
            self.digits(2, 2)?;
            if self.eat(b'.') {
                // There may be more of them than fit into a number.
                self.digits(1, 1)?;
                while self.digits(1, 1).is_some() {}
            }
            seconds = Decimal::parse(std::str::from_utf8(&self.s[start..self.pos]).ok()?).ok()?;
        }
        let before = self.pos;
        self.space();
        let timezone = match self.timezone() {
            Some(tz) => tz,
            None => {
                self.pos = before;
                0
            }
        };
        Some(Clock { hours, minutes, seconds, timezone })
    }

    /// `timezone ::= tzname | tzoffset (S? "(" S? tzname S? ")")?`
    fn timezone(&mut self) -> Option<i16> {
        if let Some(i) = self.name(&ZONE_NAMES.iter().map(|(n, _)| *n).collect::<Vec<_>>()) {
            return Some(ZONE_NAMES[i].1);
        }
        let sign = if self.eat(b'+') {
            1
        } else if self.eat(b'-') {
            -1
        } else {
            return None;
        };
        // `tzhours ":"? tzminutes?` with tzhours of one or two digits:
        // without a colon, a run of 3 or 4 digits is hours followed by two
        // minute digits (e.g. `-500` is -05:00).
        let start = self.pos;
        let run = self.s[start..].iter().take_while(|b| b.is_ascii_digit()).count();
        let hour_digits = match run {
            1 | 2 => run,
            3 => 1,
            4 => 2,
            _ => return None,
        };
        let (hours, _) = self.digits(hour_digits, hour_digits)?;
        let mut minutes = 0;
        if run >= 3 {
            minutes = self.digits(2, 2)?.0;
        } else if self.eat(b':') {
            if let Some((m, _)) = self.digits(2, 2) {
                minutes = m;
            }
        }
        if hours > 14 || minutes > 59 || (hours == 14 && minutes > 0) {
            // Out-of-range offsets are rejected as invalid values below.
            return Some(i16::MAX);
        }
        let save = self.pos;
        self.space();
        if self.eat(b'(') {
            self.space();
            self.name(&ZONE_NAMES.iter().map(|(n, _)| *n).collect::<Vec<_>>())?;
            self.space();
            if !self.eat(b')') {
                return None;
            }
        } else {
            self.pos = save;
        }
        Some(sign * (hours * 60 + minutes) as i16)
    }
}

fn build(year: i64, month: u32, day: u32, clock: Clock) -> Result<DateTime> {
    let invalid = || Error::new("FORG0010", "invalid date or time in IETF date");
    if clock.timezone == i16::MAX {
        return Err(invalid());
    }
    let month = month as u8;
    if day < 1 || day > u32::from(nimloth_xdm::atomic::days_in_month(year, month)) {
        return Err(invalid());
    }
    let midnight = clock.hours == 24 && clock.minutes == 0 && clock.seconds.is_zero();
    if (clock.hours > 23 && !midnight) || clock.minutes > 59 || clock.seconds >= Decimal::from_parts(60, 0) {
        return Err(invalid());
    }
    let value = DateTime::from_parts(
        year,
        month,
        day as u8,
        if midnight { 0 } else { clock.hours as u8 },
        clock.minutes as u8,
        clock.seconds,
        Some(clock.timezone),
    )?;
    if midnight { value.add_seconds_public(&Decimal::from_parts(86_400, 0)) } else { Ok(value) }
}
