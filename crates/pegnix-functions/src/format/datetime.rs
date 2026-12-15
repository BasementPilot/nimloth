//! `fn:format-dateTime`, `fn:format-date` and `fn:format-time`
//! (F&O 3.1 §9.8). The languages of `crate::languages` and the Gregorian
//! calendar (`AD`, `ISO`) are provided; other languages and calendars fall
//! back to English and the latter with the `[Language: en]` / `[Calendar: AD]`
//! prefixes the specification prescribes.

use pegnix_xdm::atomic::DateTime;
use pegnix_xdm::atomic::{civil_from_days, days_from_civil};
use pegnix_xdm::{Error, Result};

use crate::languages::{self, Language};
use crate::zones::{self, Place};

use super::numbering::{self, Numbering, Style};

fn picture_error(message: impl Into<String>) -> Error {
    Error::new("FOFD1340", message.into())
}

/// Which components a value has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    DateTime,
    Date,
    Time,
}

/// A parsed variable marker such as `[MNn,3-3]`.
#[derive(Debug)]
struct Marker {
    component: char,
    /// The first presentation modifier, if given.
    presentation: Option<String>,
    /// The second presentation modifier (`o`, `c`, `a`, `t`).
    second: Option<char>,
    min_width: Option<usize>,
    max_width: Option<usize>,
}

/// Largest accepted width modifier: wider output would only be padding.
const MAX_WIDTH: usize = 1_000_000;

fn width_value(s: &str) -> Result<Option<usize>> {
    if s == "*" {
        return Ok(None);
    }
    match s.parse::<usize>() {
        Ok(n) if n > MAX_WIDTH => {
            Err(Error::dynamic_limit(format!("width {n} exceeds the limit of {MAX_WIDTH} characters")))
        }
        Ok(n) if n >= 1 => Ok(Some(n)),
        _ => Err(picture_error(format!("invalid width '{s}'"))),
    }
}

fn parse_marker(text: &str) -> Result<Marker> {
    // Whitespace inside a marker is ignored.
    let text: String = text.chars().filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r')).collect();
    let mut chars = text.chars();
    let component = chars.next().ok_or_else(|| picture_error("empty variable marker"))?;
    let rest: &str = chars.as_str();
    let (modifiers, width) = match rest.rfind(',') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    let (mut min_width, mut max_width) = (None, None);
    if let Some(w) = width {
        let (min, max) = match w.split_once('-') {
            Some((a, b)) => (a, Some(b)),
            None => (w, None),
        };
        min_width = width_value(min)?;
        if let Some(max) = max {
            max_width = width_value(max)?;
        }
        if let (Some(a), Some(b)) = (min_width, max_width) {
            if b < a {
                return Err(picture_error("the maximum width is less than the minimum width"));
            }
        }
    }
    let (presentation, second) = if modifiers.is_empty() {
        (None, None)
    } else {
        let mut first = modifiers.to_owned();
        let mut second = None;
        let last = first.chars().last().unwrap_or(' ');
        // A trailing o/c/a/t is a second modifier unless it is the whole
        // first modifier (`[Fo]` is impossible, `[Yo]` means ordinal).
        if matches!(last, 'o' | 'c' | 'a' | 't') && first.chars().count() > 1 {
            first.pop();
            second = Some(last);
        } else if matches!(last, 'o' | 'c' | 't') && first.chars().count() == 1 {
            first.clear();
            second = Some(last);
        }
        ((!first.is_empty()).then_some(first), second)
    };
    Ok(Marker { component, presentation, second, min_width, max_width })
}

/// The picture split into literal text and markers.
enum Piece {
    Literal(String),
    Marker(Marker),
}

fn parse_picture(picture: &str) -> Result<Vec<Piece>> {
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut chars = picture.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '[' if chars.peek() == Some(&'[') => {
                chars.next();
                literal.push('[');
            }
            ']' if chars.peek() == Some(&']') => {
                chars.next();
                literal.push(']');
            }
            ']' => return Err(picture_error("unmatched ']' in the picture")),
            '[' => {
                let mut marker = String::new();
                loop {
                    match chars.next() {
                        Some(']') => break,
                        Some('[') => return Err(picture_error("'[' inside a variable marker")),
                        Some(c) => marker.push(c),
                        None => return Err(picture_error("unterminated variable marker")),
                    }
                }
                if !literal.is_empty() {
                    pieces.push(Piece::Literal(std::mem::take(&mut literal)));
                }
                pieces.push(Piece::Marker(parse_marker(&marker)?));
            }
            c => literal.push(c),
        }
    }
    if !literal.is_empty() {
        pieces.push(Piece::Literal(literal));
    }
    Ok(pieces)
}

/// ISO weekday 1 (Monday) .. 7 (Sunday) of a day number.
fn weekday(days: i64) -> i64 {
    // 1970-01-01 was a Thursday.
    (days + 3).rem_euclid(7) + 1
}

/// ISO week of the year.
fn iso_week(year: i64, month: u8, day: u8) -> i64 {
    let days = days_from_civil(year, month, day);
    let thursday = days - weekday(days) + 4;
    let (ty, _, _) = civil_from_days(thursday);
    (thursday - days_from_civil(ty, 1, 1)) / 7 + 1
}

/// Week of the month: week 1 is the Monday-to-Sunday week containing the
/// month's first Thursday; days before it belong to the previous month's
/// last week.
fn week_in_month(year: i64, month: u8, day: u8) -> i64 {
    let days = days_from_civil(year, month, day);
    let first_monday = |y: i64, m: u8| {
        let first = days_from_civil(y, m, 1);
        let first_thursday = first + (4 - weekday(first)).rem_euclid(7);
        first_thursday - 3
    };
    let start = first_monday(year, month);
    if days >= start {
        return (days - start) / 7 + 1;
    }
    let (py, pm) = if month == 1 { (year - 1, 12) } else { (year, month - 1) };
    (days - first_monday(py, pm)) / 7 + 1
}

/// What a component produces.
enum Value {
    Number(i64),
    Name(&'static str),
    /// Fractional seconds as decimal digits after the point.
    Fraction(String),
    Timezone(Option<i16>, bool),
}

fn component_value(marker: &Marker, value: &DateTime, kind: Kind, language: &'static Language) -> Result<Value> {
    let date_only = matches!(marker.component, 'Y' | 'M' | 'D' | 'd' | 'F' | 'W' | 'w' | 'E');
    let time_only = matches!(marker.component, 'H' | 'h' | 'P' | 'm' | 's' | 'f');
    if (kind == Kind::Time && date_only) || (kind == Kind::Date && time_only) {
        return Err(Error::new("FOFD1350", format!("component '{}' is not available", marker.component)));
    }
    let (y, mo, d) = (value.year(), value.month(), value.day());
    Ok(match marker.component {
        'Y' => Value::Number(y),
        'M' => Value::Number(i64::from(mo)),
        'D' => Value::Number(i64::from(d)),
        'd' => Value::Number(days_from_civil(y, mo, d) - days_from_civil(y, 1, 1) + 1),
        'F' => Value::Number(weekday(days_from_civil(y, mo, d))),
        'W' => Value::Number(iso_week(y, mo, d)),
        'w' => Value::Number(week_in_month(y, mo, d)),
        'H' => Value::Number(i64::from(value.hour())),
        'h' => Value::Number(match value.hour() % 12 {
            0 => 12,
            h => i64::from(h),
        }),
        'P' => Value::Name(language.halves[usize::from(value.hour() >= 12)]),
        'm' => Value::Number(i64::from(value.minute())),
        's' => Value::Number(value.second().trunc_to_integer().to_i64().unwrap_or(0)),
        'f' => {
            let s = value.second().to_string();
            Value::Fraction(s.split_once('.').map(|(_, f)| f.to_owned()).unwrap_or_default())
        }
        'Z' => Value::Timezone(value.timezone(), false),
        'z' => Value::Timezone(value.timezone(), true),
        'C' => Value::Name("ISO"),
        'E' => Value::Name(language.eras[usize::from(y > 0)]),
        other => return Err(picture_error(format!("unknown component '{other}'"))),
    })
}

fn default_presentation(component: char) -> &'static str {
    match component {
        'F' | 'P' | 'C' | 'E' => "n",
        'm' | 's' => "01",
        'Z' | 'z' => "01:01",
        _ => "1",
    }
}

fn apply_case(name: &str, presentation: &str) -> String {
    match presentation {
        "N" => name.to_uppercase(),
        "n" => name.to_lowercase(),
        _ => {
            let mut chars = name.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars.flat_map(char::to_lowercase)).collect(),
                None => String::new(),
            }
        }
    }
}

/// A name in the case and width that the marker asks for. Names longer than
/// the maximum are replaced by the longest of their usual abbreviations that
/// fits both widths. Without one they are cut to three characters (or fewer
/// if the maximum demands it, or more if the minimum does).
fn format_name(name: &str, short: &[&str], presentation: &str, marker: &Marker) -> String {
    let max = marker.max_width.unwrap_or(usize::MAX);
    let min = marker.min_width.unwrap_or(1);
    let mut name = name.to_owned();
    if name.chars().count() > max {
        if name.contains('.') {
            // "n. Chr.", "a. m.": the letters alone.
            name.retain(char::is_alphanumeric);
        }
        match short.iter().find(|s| (min..=max).contains(&s.chars().count())) {
            Some(short) => name = (*short).to_owned(),
            None if name.chars().count() > max => name = name.chars().take(min.max(3).min(max)).collect(),
            None => {}
        }
    }
    // Names with points have capitals where their language wants them.
    if presentation != "Nn" || !name.contains('.') {
        name = apply_case(&name, presentation);
    }
    let missing = min.saturating_sub(name.chars().count());
    name.extend(std::iter::repeat_n(' ', missing));
    name
}

fn format_timezone(tz: Option<i16>, gmt: bool, presentation: &str, traditional: bool) -> String {
    let Some(minutes) = tz else {
        // Military notation uses J ("juliet") for local time.
        return if presentation == "Z" && !gmt { "J".to_owned() } else { String::new() };
    };
    if traditional && minutes == 0 && !gmt {
        return "Z".to_owned();
    }
    // Without a name: use the numeric form.
    if matches!(presentation, "N" | "n" | "Nn") {
        return format_timezone(tz, gmt, "01:01", traditional);
    }
    if presentation == "Z" {
        // Military time zone letters.
        if minutes % 60 != 0 || !(-12 * 60..=12 * 60).contains(&minutes) {
            return format_timezone(tz, gmt, "01:01", traditional);
        }
        let h = minutes / 60;
        let letter = match h {
            0 => 'Z',
            1..=9 => char::from(b'A' + (h - 1) as u8),
            10..=12 => char::from(b'K' + (h - 10) as u8),
            -12..=-1 => char::from(b'N' + (-h - 1) as u8),
            _ => 'J',
        };
        return letter.to_string();
    }
    let sign = if minutes < 0 { '-' } else { '+' };
    let (h, m) = (minutes.unsigned_abs() / 60, minutes.unsigned_abs() % 60);
    let zero = presentation.chars().find_map(numbering::digit_zero).unwrap_or('0');
    let is_digit = |c: &char| numbering::digit_zero(*c).is_some();
    let digits = presentation.chars().filter(is_digit).count();
    let separator = presentation.chars().find(|c| !is_digit(c));
    let hour_digits = match separator {
        Some(sep) => presentation.split(sep).next().map_or(2, |p| p.chars().count()),
        None if digits >= 3 => digits - 2,
        None => digits,
    };
    let hours = if hour_digits >= 2 { format!("{h:02}") } else { h.to_string() };
    let body = match (digits, separator) {
        // `0` or `00`: hours, with minutes only when non-zero.
        (1 | 2, None) => {
            if m == 0 {
                hours
            } else {
                format!("{hours}:{m:02}")
            }
        }
        (_, None) => format!("{hours}{m:02}"),
        (_, Some(sep)) => format!("{hours}{sep}{m:02}"),
    };
    let body: String =
        body.chars().map(|c| c.to_digit(10).and_then(|d| char::from_u32(u32::from(zero) + d)).unwrap_or(c)).collect();
    if gmt { format!("GMT{sign}{body}") } else { format!("{sign}{body}") }
}

/// A fractional-seconds pattern: mandatory digits, then optional digit
/// signs, with grouping separators counted from the left.
struct FractionPattern {
    zero: char,
    mandatory: usize,
    width: usize,
    separators: Vec<(usize, char)>,
}

fn fraction_pattern(presentation: &str) -> Result<Option<FractionPattern>> {
    if !presentation.chars().any(|c| numbering::digit_zero(c).is_some()) {
        return Ok(None);
    }
    let mut p = FractionPattern { zero: '0', mandatory: 0, width: 0, separators: Vec::new() };
    let mut zero: Option<char> = None;
    for c in presentation.chars() {
        if c == '#' {
            p.width += 1;
        } else if let Some(z) = numbering::digit_zero(c) {
            if p.width > p.mandatory || zero.is_some_and(|existing| existing != z) {
                return Err(picture_error(format!("invalid fractional seconds picture '{presentation}'")));
            }
            zero = Some(z);
            p.mandatory += 1;
            p.width += 1;
        } else if c.is_alphanumeric() || p.width == 0 {
            return Err(picture_error(format!("invalid fractional seconds picture '{presentation}'")));
        } else {
            p.separators.push((p.width, c));
        }
    }
    p.zero = zero.unwrap_or('0');
    Ok(Some(p))
}

fn format_fraction(fraction: &str, marker: &Marker, presentation: &str) -> Result<String> {
    let pattern = fraction_pattern(presentation)?;
    let (min, max) = match &pattern {
        Some(p) => {
            let min = p.mandatory.max(marker.min_width.unwrap_or(0)).max(1);
            // A single digit without width modifiers shows every digit.
            let max = match marker.max_width {
                Some(m) => Some(m.max(min)),
                None if marker.min_width.is_some() || p.width == 1 => None,
                None => Some(p.width.max(min)),
            };
            (min, max)
        }
        None => (marker.min_width.unwrap_or(1), marker.max_width),
    };
    let mut digits: String = fraction.to_owned();
    if let Some(max) = max {
        digits.truncate(max);
    }
    while digits.len() > min && digits.ends_with('0') {
        digits.pop();
    }
    while digits.len() < min {
        digits.push('0');
    }
    let zero = pattern.as_ref().map_or('0', |p| p.zero);
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if let Some((_, sep)) = pattern.as_ref().and_then(|p| p.separators.iter().find(|(pos, _)| *pos == i && i > 0)) {
            out.push(*sep);
        }
        out.push(char::from_u32(u32::from(zero) + d.to_digit(10).unwrap_or(0)).unwrap_or(d));
    }
    Ok(out)
}

/// Converts picture errors of the numbering module to `FOFD1340`.
fn as_date_picture_error(e: Error) -> Error {
    if e.is("FODF1310") { picture_error(e.message().to_owned()) } else { e }
}

fn format_number(n: i64, marker: &Marker, presentation: &str, language: &'static Language) -> Result<String> {
    let style = Style { language, ordinal: marker.second == Some('o'), variant: None };
    let negative = n < 0;
    let numbering = numbering::primary_token(presentation).map_err(as_date_picture_error)?;
    let mut magnitude = n.unsigned_abs();
    if marker.component == 'Y' {
        // A year is truncated to its rightmost digits by a maximum width,
        // or by a digit pattern of two or more positions without width.
        let max = marker.max_width.or(match &numbering {
            Numbering::Decimal(p) if marker.min_width.is_none() && p.width >= 2 => Some(p.width),
            _ => None,
        });
        if let Some(max) = max.filter(|m| *m < 19) {
            magnitude %= 10u64.pow(max as u32);
        }
    }
    let digits = magnitude.to_string();
    let mut out = match &numbering {
        Numbering::Decimal(pattern) => {
            let mut pattern = pattern.clone();
            // A minimum width overrides the pattern's mandatory digits.
            if let Some(min) = marker.min_width {
                pattern.mandatory = min;
            }
            numbering::format_digits(&digits, &pattern) + &style.suffix(&digits)
        }
        other => numbering::format_unsigned(&digits, other, style),
    };
    if !matches!(numbering, Numbering::Decimal(_)) {
        if let Some(min) = marker.min_width {
            while out.chars().count() < min {
                out.push(' ');
            }
        }
    }
    if negative {
        out.insert(0, '-');
    }
    Ok(out)
}

fn format_component(
    marker: &Marker,
    value: &DateTime,
    kind: Kind,
    zone: Option<&str>,
    language: &'static Language,
) -> Result<String> {
    let presentation = marker.presentation.clone().unwrap_or_else(|| default_presentation(marker.component).to_owned());
    let v = component_value(marker, value, kind, language)?;
    let name_presentation = matches!(presentation.as_str(), "n" | "N" | "Nn");
    match v {
        Value::Timezone(tz, gmt) => {
            let mut out = match zone {
                Some(name) if name_presentation && tz.is_some() => apply_case(name, &presentation),
                _ => format_timezone(tz, gmt, &presentation, marker.second == Some('t')),
            };
            // Padded, but never shortened (§9.8.4.6).
            if !out.is_empty() {
                let missing = marker.min_width.unwrap_or(0).saturating_sub(out.chars().count());
                out.extend(std::iter::repeat_n(' ', missing));
            }
            Ok(out)
        }
        Value::Name(name) => {
            let p = if name_presentation { presentation.as_str() } else { "n" };
            Ok(format_name(name, &[], p, marker))
        }
        Value::Number(n) if name_presentation => {
            let name = match marker.component {
                'M' => language.months.get((n - 1) as usize),
                'F' => language.days.get((n - 1) as usize),
                _ => None,
            };
            match name {
                Some(name) => Ok(format_name(name.wide, name.short, &presentation, marker)),
                // Components without names use numbers.
                None => format_number(n, marker, "1", language),
            }
        }
        Value::Number(n) => format_number(n, marker, &presentation, language),
        Value::Fraction(fraction) => format_fraction(&fraction, marker, &presentation),
    }
}

/// Whether `calendar` (an EQName or NCName) is valid, and whether it is
/// one Pegnix supports.
fn check_calendar(calendar: &str) -> Result<bool> {
    use pegnix_xdm::chars::is_ncname;
    let c = calendar.trim();
    if c.is_empty() {
        return Ok(true);
    }
    let invalid = || picture_error(format!("invalid calendar name '{c}'"));
    let local = if let Some(rest) = c.strip_prefix("Q{") {
        let (uri, local) = rest.split_once('}').ok_or_else(invalid)?;
        if !is_ncname(local) {
            return Err(invalid());
        }
        if !uri.is_empty() {
            // Implementation-defined calendars in a namespace.
            return Ok(false);
        }
        local
    } else if let Some((prefix, local)) = c.split_once(':') {
        if !is_ncname(prefix) || !is_ncname(local) {
            return Err(invalid());
        }
        return Ok(false);
    } else {
        c
    };
    match local {
        "AD" | "ISO" => Ok(true),
        "AH" | "AME" | "AM" | "AP" | "AS" | "BE" | "CB" | "CE" | "CL" | "CS" | "EE" | "FE" | "JE" | "KE" | "KY"
        | "ME" | "MS" | "NS" | "OS" | "RS" | "SE" | "SH" | "SS" | "TE" | "VE" | "VS" => Ok(false),
        _ => Err(picture_error(format!("unknown calendar '{c}'"))),
    }
}

/// Seconds from 1970-01-01T00:00:00 to the value, in its own time zone.
fn local_seconds(value: &DateTime) -> i64 {
    let time = i64::from(value.hour()) * 3600 + i64::from(value.minute()) * 60;
    let seconds = value.second().trunc_to_integer().to_i64().unwrap_or(0);
    days_from_civil(value.year(), value.month(), value.day()).saturating_mul(86_400).saturating_add(time + seconds)
}

/// The value as seen at `place`, and the name of its time zone (§9.8.4.8).
///
/// If the place is a time zone, the value is adjusted to the offset of the
/// zone at that time, or to its standard time if the value has no date. A
/// value without a timezone gets the offset, as with
/// `fn:adjust-dateTime-to-timezone`. A country only gives names to offsets.
/// Other places are ignored, as the default place is none.
fn at_place(value: &DateTime, kind: Kind, place: Option<&str>) -> Result<(DateTime, Option<&'static str>)> {
    let time = (kind != Kind::Time).then(|| local_seconds(value));
    let offset = value.timezone();
    let utc = time.map(|t| t.saturating_sub(i64::from(offset.unwrap_or(0)) * 60));
    match place.map(str::trim).and_then(Place::find) {
        None => Ok((value.clone(), None)),
        Some(Place::Country(zones)) => {
            let name = offset.and_then(|offset| zones::name_in_country(zones, offset, utc));
            Ok((value.clone(), name))
        }
        Some(Place::Zone(zone)) => {
            let local = match (time, utc) {
                (Some(time), _) if offset.is_none() => zone.at_local(time),
                (_, Some(utc)) => zone.at(utc),
                _ => zone.standard(),
            };
            Ok((value.adjust_timezone_public(Some(local.offset()), 0)?, local.name()))
        }
    }
}

/// Formats a date/time value with `picture`.
pub(crate) fn format(
    value: &DateTime,
    kind: Kind,
    picture: &str,
    language: Option<&str>,
    calendar: Option<&str>,
    place: Option<&str>,
) -> Result<String> {
    let pieces = parse_picture(picture)?;
    let (value, zone) = at_place(value, kind, place)?;
    let mut out = String::new();
    let calendar_supported = match calendar {
        Some(c) => check_calendar(c)?,
        None => true,
    };
    let language = match language.filter(|l| !l.is_empty()) {
        Some(requested) => languages::find(requested).unwrap_or_else(|| {
            out.push_str("[Language: en]");
            languages::english()
        }),
        None => languages::english(),
    };
    if !calendar_supported {
        out.push_str("[Calendar: AD]");
    }
    for piece in &pieces {
        match piece {
            Piece::Literal(l) => out.push_str(l),
            Piece::Marker(m) => out.push_str(&format_component(m, &value, kind, zone, language)?),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pegnix_xdm::AtomicType;

    fn f(value: &str, kind: Kind, picture: &str) -> String {
        let t = match kind {
            Kind::DateTime => AtomicType::DateTime,
            Kind::Date => AtomicType::Date,
            Kind::Time => AtomicType::Time,
        };
        format(&DateTime::parse(value, t).unwrap(), kind, picture, None, None, None).unwrap()
    }

    #[test]
    fn spec_examples() {
        let d = "2002-12-31";
        assert_eq!(f(d, Kind::Date, "[Y0001]-[M01]-[D01]"), "2002-12-31");
        assert_eq!(f(d, Kind::Date, "[M]-[D]-[Y]"), "12-31-2002");
        assert_eq!(f(d, Kind::Date, "[D]-[M]-[Y]"), "31-12-2002");
        assert_eq!(f(d, Kind::Date, "[D1] [MI] [Y]"), "31 XII 2002");
        assert_eq!(f(d, Kind::Date, "[D1o] [MNn], [Y]"), "31st December, 2002");
        assert_eq!(f(d, Kind::Date, "[D01] [MN,*-3] [Y0001]"), "31 DEC 2002");
        assert_eq!(f(d, Kind::Date, "[MNn] [D], [Y]"), "December 31, 2002");
        assert_eq!(f(d, Kind::Date, "[D] [MNn], [Y]"), "31 December, 2002");
        assert_eq!(f(d, Kind::Date, "[[[Y0001]-[M01]-[D01]]]"), "[2002-12-31]");
        assert_eq!(f(d, Kind::Date, "[YWw]"), "Two Thousand Two");
        assert_eq!(f(d, Kind::Date, "[FNn], [D1o] [MNn]"), "Tuesday, 31st December");
        assert_eq!(f(d, Kind::Date, "[Y01]"), "02");
        let t = "15:58:45.762+02:00";
        assert_eq!(f(t, Kind::Time, "[h]:[m01] [PN]"), "3:58 PM");
        assert_eq!(f(t, Kind::Time, "[h]:[m01]:[s01] [Pn]"), "3:58:45 pm");
        assert_eq!(f(t, Kind::Time, "[H01]:[m01]:[s01].[f001]"), "15:58:45.762");
        assert_eq!(f(t, Kind::Time, "[H01]:[m01] [z]"), "15:58 GMT+02:00");
        assert_eq!(f(t, Kind::Time, "[H01]:[m01] [Z]"), "15:58 +02:00");
        assert_eq!(f("2002-12-31T15:58:45+00:00", Kind::DateTime, "[Z0]"), "+0");
        assert_eq!(f("2002-12-31T15:58:45+00:00", Kind::DateTime, "[Z0:00t]"), "Z");
    }

    #[test]
    fn errors() {
        let date = DateTime::parse("2002-12-31", AtomicType::Date).unwrap();
        assert!(format(&date, Kind::Date, "[H]", None, None, None).unwrap_err().is("FOFD1350"));
        assert!(format(&date, Kind::Date, "[Q]", None, None, None).unwrap_err().is("FOFD1340"));
        assert!(format(&date, Kind::Date, "]", None, None, None).unwrap_err().is("FOFD1340"));
        assert!(format(&date, Kind::Date, "[Y,3-2]", None, None, None).unwrap_err().is("FOFD1340"));
    }
}
