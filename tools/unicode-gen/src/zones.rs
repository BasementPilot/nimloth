//! Generates `crates/nimloth-functions/src/zones/table.rs` from the IANA time
//! zone database (`tzdata.zi`, `zone.tab`, `iso3166.tab` and `version` of a
//! release of tzdb). The zones are compiled as `zic` does: into the times at
//! which their clocks change and, if the changes go on forever, the rules
//! for the years after the last of these.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use nimloth_xdm::atomic::{civil_from_days, days_from_civil, days_in_month};

const DAY: i64 = 86_400;

/// What a time of day refers to.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Clock {
    Wall,
    Standard,
    Universal,
}

/// `(day, weekday)`: a positive day is the first such weekday on or after
/// it, a negative one the last on or before it (cut to the length of the
/// month). Without a weekday it is that day.
#[derive(Clone, Copy, PartialEq, Debug)]
struct On {
    day: i8,
    weekday: Option<u8>,
}

#[derive(Clone, Debug)]
struct Rule {
    from: i64,
    /// `None` for rules that apply forever.
    to: Option<i64>,
    month: u8,
    on: On,
    at: i64,
    clock: Clock,
    save: i64,
    dst: bool,
    letters: String,
}

#[derive(Debug)]
enum Saving {
    Fixed(i64, bool),
    Rules(String),
}

#[derive(Debug)]
struct Line {
    offset: i64,
    saving: Saving,
    format: String,
    /// Local seconds, what they refer to, and the year.
    until: Option<(i64, Clock, i64)>,
}

/// Offset in seconds, daylight saving time, abbreviation.
type Kind = (i64, bool, String);

/// Month, day, weekday, seconds from the start of that day in UTC, and the
/// state from then on.
type Final = (u8, i8, u8, i64, Kind);

#[derive(Default, Debug)]
struct Compiled {
    first: Option<Kind>,
    changes: Vec<(i64, Kind)>,
    forever: Vec<Final>,
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const WEEKDAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/// The index of the name that starts with `word`.
fn named(word: &str, names: &[&str]) -> Result<u8, String> {
    let word = word.to_ascii_lowercase();
    let mut found = names.iter().enumerate().filter(|(_, n)| n.starts_with(&word));
    match (found.next(), found.next()) {
        (Some((i, _)), None) => Ok(i as u8),
        _ => Err(format!("ambiguous or unknown name '{word}'")),
    }
}

fn number<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad number '{s}'"))
}

/// `-h:mm:ss` in seconds.
fn seconds(s: &str) -> Result<i64, String> {
    if s == "-" {
        return Ok(0);
    }
    let (sign, rest) = s.strip_prefix('-').map_or((1, s), |r| (-1, r));
    let mut total = 0;
    let mut unit = 3600;
    for part in rest.split(':') {
        total += number::<i64>(part)? * unit;
        unit /= 60;
    }
    Ok(sign * total)
}

fn time(s: &str) -> Result<(i64, Clock), String> {
    let (digits, clock) = match s.chars().last() {
        Some('w') => (&s[..s.len() - 1], Clock::Wall),
        Some('s') => (&s[..s.len() - 1], Clock::Standard),
        Some('u' | 'g' | 'z') => (&s[..s.len() - 1], Clock::Universal),
        _ => (s, Clock::Wall),
    };
    Ok((seconds(digits)?, clock))
}

fn saving(s: &str) -> Result<(i64, bool), String> {
    if let Some(s) = s.strip_suffix('s') {
        return Ok((seconds(s)?, false));
    }
    if let Some(s) = s.strip_suffix('d') {
        return Ok((seconds(s)?, true));
    }
    let save = seconds(s)?;
    Ok((save, save != 0))
}

fn on(s: &str) -> Result<On, String> {
    if let Some(weekday) = s.strip_prefix("last") {
        return Ok(On { day: -31, weekday: Some(named(weekday, &WEEKDAYS)?) });
    }
    if let Some((weekday, day)) = s.split_once(">=") {
        return Ok(On { day: number(day)?, weekday: Some(named(weekday, &WEEKDAYS)?) });
    }
    if let Some((weekday, day)) = s.split_once("<=") {
        return Ok(On { day: -number::<i8>(day)?, weekday: Some(named(weekday, &WEEKDAYS)?) });
    }
    Ok(On { day: number(s)?, weekday: None })
}

/// The day (since 1970) that `on` selects.
fn day_of(year: i64, month: u8, on: On) -> i64 {
    let length = days_in_month(year, month);
    let Some(weekday) = on.weekday else {
        return days_from_civil(year, month, on.day.unsigned_abs());
    };
    let day = days_from_civil(year, month, on.day.unsigned_abs().min(length));
    // 1970-01-01 was a Thursday.
    let distance = (i64::from(weekday) - (day + 3)).rem_euclid(7);
    if on.day > 0 || distance == 0 { day + distance } else { day + distance - 7 }
}

impl Rule {
    fn parse(fields: &[&str]) -> Result<(String, Rule), String> {
        let [_, name, from, to, _, month, day, at, save, letters] = fields else {
            return Err("a rule needs ten fields".to_owned());
        };
        let from = number(from)?;
        let to = match *to {
            "o" => Some(from),
            "ma" => None,
            year => Some(number(year)?),
        };
        let (at, clock) = time(at)?;
        let (save, dst) = saving(save)?;
        let letters = if *letters == "-" { String::new() } else { (*letters).to_owned() };
        let rule = Rule { from, to, month: named(month, &MONTHS)? + 1, on: on(day)?, at, clock, save, dst, letters };
        Ok(((*name).to_owned(), rule))
    }

    /// The time of the change in `year`, with the state before it.
    fn time(&self, year: i64, offset: i64, save: i64) -> i64 {
        day_of(year, self.month, self.on) * DAY + self.utc(offset, save)
    }

    fn utc(&self, offset: i64, save: i64) -> i64 {
        to_utc(self.at, self.clock, offset, save)
    }
}

fn to_utc(local: i64, clock: Clock, offset: i64, save: i64) -> i64 {
    match clock {
        Clock::Wall => local - offset - save,
        Clock::Standard => local - offset,
        Clock::Universal => local,
    }
}

impl Line {
    fn parse(fields: &[&str]) -> Result<Line, String> {
        let [offset, rules, format, until @ ..] = fields else {
            return Err("a zone needs three fields".to_owned());
        };
        let saving = match *rules {
            "-" => Saving::Fixed(0, false),
            s if s.starts_with(|c: char| c.is_ascii_digit() || c == '-') => {
                let (save, dst) = saving(s)?;
                Saving::Fixed(save, dst)
            }
            name => Saving::Rules(name.to_owned()),
        };
        let until = match until {
            [] => None,
            [year, rest @ ..] => {
                let year = number(year)?;
                let month = rest.first().map_or(Ok(0), |m| named(m, &MONTHS))? + 1;
                let day = rest.get(1).map_or(Ok(On { day: 1, weekday: None }), |d| on(d))?;
                let (at, clock) = rest.get(2).map_or(Ok((0, Clock::Wall)), |t| time(t))?;
                Some((day_of(year, month, day) * DAY + at, clock, year))
            }
        };
        Ok(Line { offset: seconds(offset)?, saving, format: (*format).to_owned(), until })
    }

    fn kind(&self, save: i64, dst: bool, letters: &str) -> Kind {
        let offset = self.offset + save;
        let name = if self.format == "%z" {
            let a = offset.abs();
            let mut name = format!("{}{:02}", if offset < 0 { '-' } else { '+' }, a / 3600);
            if a % 3600 != 0 {
                let _ = write!(name, "{:02}", a / 60 % 60);
            }
            if a % 60 != 0 {
                let _ = write!(name, "{:02}", a % 60);
            }
            name
        } else if let Some((standard, daylight)) = self.format.split_once('/') {
            (if dst { daylight } else { standard }).to_owned()
        } else {
            self.format.replace("%s", letters)
        };
        (offset, dst, name)
    }
}

impl Compiled {
    fn push(&mut self, time: i64, kind: Kind) {
        if self.first.is_none() {
            self.first = Some(kind);
        } else {
            self.changes.push((time, kind));
        }
    }

    /// Drops changes to what holds already, and joins changes as `zic` does:
    /// if the clocks that were set at one change have not got past the time
    /// they showed before it, the next change replaces it. (The end of a line
    /// of a zone is often the time of a change of the next line's rules.)
    fn tidy(&mut self) {
        let Some(first) = self.first.clone() else { return };
        let mut kept: Vec<(i64, Kind)> = Vec::new();
        for (time, kind) in self.changes.drain(..) {
            if let Some((last, set)) = kept.last() {
                let before = kept.len().checked_sub(2).map_or(first.0, |i| kept[i].1.0);
                if time + set.0 <= last + before {
                    let at = *last;
                    kept.pop();
                    kept.push((at, kind));
                    continue;
                }
            }
            kept.push((time, kind));
        }
        let mut current = first;
        kept.retain(|(_, kind)| std::mem::replace(&mut current, kind.clone()) != *kind);
        self.changes = kept;
    }
}

fn compile(lines: &[Line], rules: &BTreeMap<String, Vec<Rule>>) -> Result<Compiled, String> {
    let mut out = Compiled::default();
    let mut start = i64::MIN;
    for line in lines {
        let until = |save: i64| line.until.map(|(t, clock, _)| to_utc(t, clock, line.offset, save));
        let name = match &line.saving {
            Saving::Fixed(save, dst) => {
                out.push(start, line.kind(*save, *dst, ""));
                start = until(*save).unwrap_or(i64::MAX);
                continue;
            }
            Saving::Rules(name) => name,
        };
        let rules = rules.get(name).ok_or_else(|| format!("no rules '{name}'"))?;
        // The years after the last one in which something is special.
        let special = rules.iter().map(|r| r.to.unwrap_or(r.from)).max().unwrap_or(0);
        let started = if start == i64::MIN { 0 } else { civil_from_days(start.div_euclid(DAY)).0 };
        let last = line.until.map_or(special.max(started) + 1, |(_, _, year)| year + 1);
        let mut events: Vec<(i64, i64, &Rule)> = Vec::new();
        for rule in rules {
            for year in rule.from..=rule.to.unwrap_or(last).min(last) {
                events.push((rule.time(year, 0, 0), year, rule));
            }
        }
        events.sort_by_key(|e| e.0);
        // Before the first change: standard time with the letters of the
        // first rule for it.
        let standard = events.iter().find(|e| e.2.save == 0).map_or("", |e| e.2.letters.as_str());
        let mut save = 0;
        let mut kind = line.kind(0, false, standard);
        let mut pending = true;
        for (_, year, rule) in &events {
            let time = rule.time(*year, line.offset, save);
            if until(save).is_some_and(|end| time >= end) {
                break;
            }
            if time > start && pending {
                out.push(start, kind.clone());
                pending = false;
            }
            (save, kind) = (rule.save, line.kind(rule.save, rule.dst, &rule.letters));
            if time > start {
                out.push(time, kind.clone());
            }
        }
        if pending {
            out.push(start, kind);
        }
        if line.until.is_none() {
            let mut forever: Vec<&Rule> = rules.iter().filter(|r| r.to.is_none()).collect();
            forever.sort_by_key(|r| r.time(last, 0, 0));
            if forever.len() > 1 {
                for (i, rule) in forever.iter().enumerate() {
                    let before = forever[(i + forever.len() - 1) % forever.len()].save;
                    let weekday = rule.on.weekday.ok_or("a rule forever without a weekday")?;
                    let kind = line.kind(rule.save, rule.dst, &rule.letters);
                    out.forever.push((rule.month, rule.on.day, weekday, rule.utc(line.offset, before), kind));
                }
            }
        }
        start = until(save).unwrap_or(i64::MAX);
    }
    out.tidy();
    Ok(out)
}

pub fn generate(dir: &Path) -> Result<String, String> {
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).map_err(|e| format!("cannot read {name}: {e}"));
    let mut rules: BTreeMap<String, Vec<Rule>> = BTreeMap::new();
    let mut zones: BTreeMap<String, Vec<Line>> = BTreeMap::new();
    let mut links: BTreeMap<String, String> = BTreeMap::new();
    let mut open: Option<String> = None;
    for line in read("tzdata.zi")?.lines().filter(|l| !l.starts_with('#')) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let current = open.take();
        let mut add = |name: &str, fields: &[&str]| -> Result<(), String> {
            let line = Line::parse(fields)?;
            open = line.until.map(|_| name.to_owned());
            zones.entry(name.to_owned()).or_default().push(line);
            Ok(())
        };
        match (current, fields.as_slice()) {
            (_, []) => {}
            (Some(name), fields) => add(&name, fields)?,
            (None, ["R", ..]) => {
                let (name, rule) = Rule::parse(&fields)?;
                rules.entry(name).or_default().push(rule);
            }
            (None, ["Z", name, fields @ ..]) => add(name, fields)?,
            (None, ["L", target, name]) => drop(links.insert((*name).to_owned(), (*target).to_owned())),
            _ => return Err(format!("unknown line '{line}'")),
        }
    }
    let compiled: BTreeMap<&str, Compiled> =
        zones.iter().map(|(n, z)| Ok((n.as_str(), compile(z, &rules)?))).collect::<Result<_, String>>()?;
    let mut countries: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in read("iso3166.tab")?.lines().filter(|l| !l.starts_with('#')) {
        countries.insert(line.split('\t').next().unwrap_or_default().to_owned(), Vec::new());
    }
    for line in read("zone.tab")?.lines().filter(|l| !l.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        let country = fields.first().and_then(|c| countries.get_mut(*c)).ok_or("zone of an unknown country")?;
        country.push(fields.get(2).ok_or("zone.tab needs three columns")?.to_string());
    }
    emit(read("version")?.trim(), &compiled, &links, &countries)
}

fn emit(
    version: &str,
    compiled: &BTreeMap<&str, Compiled>,
    links: &BTreeMap<String, String>,
    countries: &BTreeMap<String, Vec<String>>,
) -> Result<String, String> {
    let mut kinds: Vec<Kind> = Vec::new();
    let mut kind = |k: &Kind| {
        kinds.iter().position(|x| x == k).unwrap_or_else(|| {
            kinds.push(k.clone());
            kinds.len() - 1
        })
    };
    let (mut zones, mut changes, mut forever) = (String::new(), String::new(), String::new());
    let (mut change_count, mut forever_count) = (0, 0);
    for (name, zone) in compiled {
        let first = kind(zone.first.as_ref().ok_or("an empty zone")?);
        let end = (change_count + zone.changes.len(), forever_count + zone.forever.len());
        let _ = writeln!(
            zones,
            "    Zone {{ first: {first}, changes: ({change_count}, {}), forever: ({forever_count}, {}) }}, // {name}",
            end.0, end.1
        );
        (change_count, forever_count) = end;
        for (time, k) in &zone.changes {
            let _ = writeln!(changes, "    ({time}, {}),", kind(k));
        }
        for (month, day, weekday, utc, k) in &zone.forever {
            let k = kind(k);
            let _ = writeln!(
                forever,
                "    Yearly {{ month: {month}, day: {day}, weekday: {weekday}, seconds: {utc}, kind: {k} }},"
            );
        }
    }
    let index = |name: &str| -> Result<usize, String> {
        let target = links.get(name).map_or(name, String::as_str);
        compiled.keys().position(|n| *n == target).ok_or_else(|| format!("unknown zone '{name}'"))
    };
    let mut names: Vec<&str> = compiled.keys().copied().chain(links.keys().map(String::as_str)).collect();
    names.sort_by_key(|n| n.to_ascii_lowercase());
    let mut out = format!(
        "//! The IANA time zone database, version {version}. GENERATED by\n\
         //! tools/unicode-gen — do not edit.\n//!\n\
         //! Regenerate with `cargo run -p nimloth-unicode-gen -- --zones <tzdb directory> <this file>`.\n//!\n\
         //! The time zone database is in the public domain.\n\n\
         use super::{{Yearly, Zone}};\n\n\
         /// The names of zones, by their lowercase form, with indexes into [`ZONES`].\n\
         pub static NAMES: &[(&str, u16)] = &[\n"
    );
    for name in names {
        let _ = writeln!(out, "    ({name:?}, {}),", index(name)?);
    }
    out.push_str("];\n\n/// The country codes of ISO 3166-1, with indexes into [`ZONES`].\n");
    out.push_str("pub static COUNTRIES: &[(&str, &[u16])] = &[\n");
    for (country, zones) in countries {
        let zones = zones.iter().map(|z| index(z)).collect::<Result<Vec<_>, _>>()?;
        let _ = writeln!(out, "    ({country:?}, &{zones:?}),");
    }
    out.push_str("];\n\n/// The zones, with ranges of [`CHANGES`] and [`FOREVER`].\npub static ZONES: &[Zone] = &[\n");
    out.push_str(&zones);
    out.push_str("];\n\n/// `(offset from UTC in seconds, daylight saving time, abbreviation)`.\n");
    out.push_str("pub static KINDS: &[(i32, bool, &str)] = &[\n");
    for (offset, dst, name) in &kinds {
        let _ = writeln!(out, "    ({offset}, {dst}, {name:?}),");
    }
    out.push_str(
        "];\n\n/// `(seconds since 1970 in UTC, index into KINDS)`.\npub static CHANGES: &[(i64, u16)] = &[\n",
    );
    out.push_str(&changes);
    out.push_str("];\n\n/// The changes of every year after the last one in [`CHANGES`].\n");
    out.push_str("pub static FOREVER: &[Yearly] = &[\n");
    out.push_str(&forever);
    out.push_str("];\n");
    Ok(out)
}
