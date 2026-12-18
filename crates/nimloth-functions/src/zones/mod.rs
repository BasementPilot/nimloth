//! Time zones by name (`America/New_York`) and by country, for the `$place`
//! argument of the functions that format dates and times (F&O 3.1 §9.8.4.8).
//! The table is generated from the IANA time zone database.

#[allow(clippy::unreadable_literal)]
mod table;

use nimloth_xdm::atomic::{civil_from_days, days_from_civil, days_in_month};

use table::{CHANGES, COUNTRIES, FOREVER, KINDS, NAMES, ZONES};

const DAY: i64 = 86_400;
/// The largest offset of a date/time value in minutes.
const MAX_OFFSET: i64 = 14 * 60;

/// A change of the clocks that recurs every year.
struct Yearly {
    month: u8,
    /// The first `weekday` on or after this day, or, if negative, the last
    /// one on or before it.
    day: i8,
    /// From Monday, 0.
    weekday: u8,
    /// From the start of the day in UTC.
    seconds: i32,
    /// What holds from then on, as an index into `KINDS`.
    kind: u16,
}

impl Yearly {
    fn time(&self, year: i64) -> i64 {
        let limit = self.day.unsigned_abs().min(days_in_month(year, self.month));
        let day = days_from_civil(year, self.month, limit);
        // 1970-01-01 was a Thursday.
        let distance = (i64::from(self.weekday) - day - 3).rem_euclid(7);
        let day = if self.day > 0 || distance == 0 { day + distance } else { day + distance - 7 };
        day * DAY + i64::from(self.seconds)
    }
}

/// A time zone.
pub(crate) struct Zone {
    /// What holds before the first change.
    first: u16,
    /// The range of its changes.
    changes: (u32, u32),
    /// The range of its changes of every later year.
    forever: (u16, u16),
}

/// What holds in a zone at some time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct LocalTime {
    /// The offset from UTC in seconds.
    seconds: i32,
    dst: bool,
    abbreviation: &'static str,
}

impl LocalTime {
    fn of(kind: u16) -> LocalTime {
        let (seconds, dst, abbreviation) = KINDS.get(usize::from(kind)).copied().unwrap_or((0, false, "UTC"));
        LocalTime { seconds, dst, abbreviation }
    }

    /// The offset in minutes. Those of local mean time (before standard time
    /// was introduced) are rounded, since values have no seconds in offsets.
    pub(crate) fn offset(&self) -> i16 {
        (i64::from(self.seconds) + 30).div_euclid(60) as i16
    }

    /// The abbreviation, unless it is only the offset (`+03`).
    pub(crate) fn name(&self) -> Option<&'static str> {
        Some(self.abbreviation).filter(|a| !a.starts_with(['+', '-']))
    }

    /// Whether values can have this offset. Places that changed to the other
    /// side of the date line had offsets of more than 14 hours before.
    fn representable(&self) -> bool {
        i64::from(self.offset()).abs() <= MAX_OFFSET
    }
}

impl Zone {
    fn changes(&self) -> &'static [(i64, u16)] {
        CHANGES.get(self.changes.0 as usize..self.changes.1 as usize).unwrap_or_default()
    }

    fn forever(&self) -> &'static [Yearly] {
        FOREVER.get(usize::from(self.forever.0)..usize::from(self.forever.1)).unwrap_or_default()
    }

    /// What holds at `time` (seconds since 1970 in UTC).
    pub(crate) fn at(&self, time: i64) -> LocalTime {
        let changes = self.changes();
        let after = changes.partition_point(|(t, _)| *t <= time);
        if after == changes.len() && !self.forever().is_empty() {
            let year = civil_from_days(time.div_euclid(DAY)).0;
            // The rules say what holds, if one applied after the last change.
            let last = changes.last().map_or(i64::MIN, |(t, _)| *t);
            let past = self.forever().iter().flat_map(|y| [(y.time(year - 1), y.kind), (y.time(year), y.kind)]);
            if let Some((_, kind)) = past.filter(|(t, _)| *t <= time && *t > last).max_by_key(|(t, _)| *t) {
                return LocalTime::of(kind);
            }
        }
        let found = match after.checked_sub(1).and_then(|i| changes.get(i)) {
            Some((_, kind)) => LocalTime::of(*kind),
            None => LocalTime::of(self.first),
        };
        if found.representable() {
            return found;
        }
        let later = changes.iter().skip(after).map(|(_, kind)| LocalTime::of(*kind));
        later.into_iter().find(LocalTime::representable).unwrap_or(found)
    }

    /// What holds when the clocks show `time` (as [`Zone::at`], but in local
    /// time): the first of both if they show it twice, and what held before
    /// if they skip it.
    pub(crate) fn at_local(&self, time: i64) -> LocalTime {
        let before = self.at(time.saturating_sub(DAY));
        let candidates = [before, self.at(time.saturating_add(DAY))];
        let fits = |l: &LocalTime| self.at(time.saturating_sub(i64::from(l.seconds))).seconds == l.seconds;
        candidates.into_iter().find(fits).unwrap_or(before)
    }

    /// The standard time that the zone has now.
    pub(crate) fn standard(&self) -> LocalTime {
        let kinds = self.forever().iter().map(|y| y.kind).chain(self.changes().iter().rev().map(|(_, kind)| *kind));
        kinds.map(LocalTime::of).find(|l| !l.dst).unwrap_or_else(|| LocalTime::of(self.first))
    }
}

/// What a `$place` argument identifies.
pub(crate) enum Place {
    Zone(&'static Zone),
    /// The zones of a country, the most important ones first.
    Country(&'static [u16]),
}

impl Place {
    /// A country code of ISO 3166-1 or the name of a zone, without regard
    /// to case. (Some names of zones, such as `GB`, are also country codes.
    /// These are taken as that.)
    pub(crate) fn find(name: &str) -> Option<Place> {
        let upper = name.to_ascii_uppercase();
        if let Ok(i) = COUNTRIES.binary_search_by(|(code, _)| (*code).cmp(upper.as_str())) {
            return COUNTRIES.get(i).map(|(_, zones)| Place::Country(zones));
        }
        let lower = name.to_ascii_lowercase();
        let i = NAMES.binary_search_by(|(n, _)| n.bytes().map(|b| b.to_ascii_lowercase()).cmp(lower.bytes())).ok()?;
        NAMES.get(i).and_then(|(_, zone)| ZONES.get(usize::from(*zone))).map(Place::Zone)
    }
}

/// The name that the offset (in minutes) has in a country, at a time in UTC
/// if it is known.
pub(crate) fn name_in_country(zones: &[u16], offset: i16, time: Option<i64>) -> Option<&'static str> {
    let zones = zones.iter().filter_map(|z| ZONES.get(usize::from(*z)));
    let local = zones.map(|z| time.map_or_else(|| z.standard(), |t| z.at(t)));
    let named = local.filter(|l| l.offset() == offset).find_map(|l| l.name());
    // The example in F&O §9.8.4.6 has names for these in the United States.
    named.or(match offset {
        0 => Some("GMT"),
        330 => Some("IST"),
        _ => None,
    })
}
