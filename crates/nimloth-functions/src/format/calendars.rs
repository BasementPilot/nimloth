//! Calendars for the date formatting functions (F&O 3.1 §9.8.4.3): the fields
//! of a day in a calendar that has fixed rules.
//!
//! Days are counted from 1970-01-01, as in `nimloth_xdm`.

use nimloth_xdm::atomic::{civil_from_days, days_from_civil, is_leap};

/// The Julian day number of 1970-01-01.
const UNIX_EPOCH: i64 = 2_440_588;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Calendar {
    /// `AD`, `ISO`
    Gregorian,
    /// `CE`: the Gregorian calendar with other names of the eras.
    Common,
    /// `OS`: the Julian calendar.
    Julian,
    /// `BE`: the Gregorian calendar with the years of the Thai calendar.
    Buddhist,
    /// `AH`: the tabular Islamic calendar with leap years 2, 5, 7, 10, 13, 16,
    /// 18, 21, 24, 26 and 29 of 30, from 16 July 622 (Julian).
    Islamic,
    /// `AM`
    Hebrew,
    /// `SH`: the calendar of Iran.
    Persian,
    /// `EE`
    Ethiopian,
    /// `JE`: the Gregorian calendar with the years of the Japanese eras.
    Japanese,
    /// `SE`: the national calendar of India.
    Indian,
}

/// A day in a calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fields {
    pub year: i64,
    /// The place of the month in the year, from 1.
    pub month: i64,
    pub day: i64,
    /// Which name the month has, from 0.
    pub month_name: usize,
    /// Which name the era has, from 0.
    pub era: usize,
    /// The first day of the year and of the month.
    pub year_start: i64,
    pub month_start: i64,
}

/// The first days of the Japanese eras since the Gregorian calendar came into
/// use in Japan, with the year before the first year of the era.
const JAPANESE_ERAS: [((i64, u8, u8), i64); 5] =
    [((1873, 1, 1), 1867), ((1912, 7, 30), 1911), ((1926, 12, 25), 1925), ((1989, 1, 8), 1988), ((2019, 5, 1), 2018)];

impl Fields {
    pub fn gregorian(days: i64) -> Fields {
        gregorian(days)
    }
}

impl Calendar {
    /// The calendar with a code of F&O, if Nimloth has it.
    pub fn find(code: &str) -> Option<Calendar> {
        Some(match code {
            "AD" | "ISO" => Calendar::Gregorian,
            "CE" => Calendar::Common,
            "OS" => Calendar::Julian,
            "BE" => Calendar::Buddhist,
            "AH" => Calendar::Islamic,
            "AM" => Calendar::Hebrew,
            "SH" => Calendar::Persian,
            "EE" => Calendar::Ethiopian,
            "JE" => Calendar::Japanese,
            "SE" => Calendar::Indian,
            _ => return None,
        })
    }

    /// What the component `C` shows.
    pub fn code(self) -> &'static str {
        match self {
            Calendar::Gregorian => "ISO",
            Calendar::Common => "CE",
            Calendar::Julian => "OS",
            Calendar::Buddhist => "BE",
            Calendar::Islamic => "AH",
            Calendar::Hebrew => "AM",
            Calendar::Persian => "SH",
            Calendar::Ethiopian => "EE",
            Calendar::Japanese => "JE",
            Calendar::Indian => "SE",
        }
    }

    /// The fields of a day. `None` if the calendar starts later, or if its
    /// rules do not hold at that time.
    pub fn fields(self, days: i64) -> Option<Fields> {
        let fields = match self {
            Calendar::Gregorian | Calendar::Common => return Some(gregorian(days)),
            Calendar::Julian => return Some(julian(days)),
            Calendar::Buddhist => {
                let g = gregorian(days);
                Fields { year: g.year + 543, era: 0, ..g }
            }
            Calendar::Japanese => {
                let start = |(y, m, d): (i64, u8, u8)| days_from_civil(y, m, d);
                let era = JAPANESE_ERAS.iter().rposition(|(first, _)| start(*first) <= days)?;
                let g = gregorian(days);
                Fields { year: g.year - JAPANESE_ERAS[era].1, era, ..g }
            }
            Calendar::Islamic => islamic(days),
            Calendar::Hebrew => hebrew(days)?,
            Calendar::Persian => persian(days)?,
            Calendar::Ethiopian => ethiopian(days),
            Calendar::Indian => indian(days),
        };
        (fields.year > 0).then_some(fields)
    }
}

fn gregorian(days: i64) -> Fields {
    let (year, month, day) = civil_from_days(days);
    Fields {
        year,
        month: i64::from(month),
        day: i64::from(day),
        month_name: usize::from(month) - 1,
        era: usize::from(year > 0),
        year_start: days_from_civil(year, 1, 1),
        month_start: days - i64::from(day) + 1,
    }
}

/// The day `1 March` of a Julian year.
fn julian_march(year: i64) -> i64 {
    // 1 March of the year 0 has the Julian day number 1721118.
    365 * year + year.div_euclid(4) + 1_721_118 - UNIX_EPOCH
}

fn julian(days: i64) -> Fields {
    // Years that start in March have the leap day at their end.
    let since = days - julian_march(0);
    let march_year = (4 * since + 3).div_euclid(1461);
    let day = days - julian_march(march_year);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5;
    let (year, month) = if month < 10 { (march_year, month + 3) } else { (march_year + 1, month - 9) };
    Fields {
        year,
        month,
        day: day + 1,
        month_name: (month - 1) as usize,
        era: usize::from(year > 0),
        // January and February have 59 days, 60 in leap years.
        year_start: julian_march(year) - if year.rem_euclid(4) == 0 { 60 } else { 59 },
        month_start: days - day,
    }
}

/// The fields for the months that start on certain days of a year.
fn in_year(days: i64, year: i64, year_start: i64, month_start: impl Fn(i64) -> i64, months: i64) -> Fields {
    let day = days - year_start;
    let month = (1..months).rev().find(|m| month_start(*m) <= day).unwrap_or(0);
    let month_start = year_start + month_start(month);
    Fields {
        year,
        month: month + 1,
        day: days - month_start + 1,
        month_name: month as usize,
        era: 0,
        year_start,
        month_start,
    }
}

fn islamic(days: i64) -> Fields {
    const EPOCH: i64 = 1_948_440 - UNIX_EPOCH;
    let year = (30 * (days - EPOCH) + 10_646).div_euclid(10_631);
    let start = EPOCH + 354 * (year - 1) + (3 + 11 * year).div_euclid(30);
    // 30 and 29 days in turn.
    in_year(days, year, start, |m| (59 * m + 1) / 2, 12)
}

fn ethiopian(days: i64) -> Fields {
    const EPOCH: i64 = 1_724_221 - UNIX_EPOCH;
    let year = (4 * (days - EPOCH) + 1463).div_euclid(1461);
    in_year(days, year, EPOCH + 365 * (year - 1) + year.div_euclid(4), |m| 30 * m, 13)
}

fn indian(days: i64) -> Fields {
    let (gregorian, ..) = civil_from_days(days);
    let start = |g: i64| days_from_civil(g, 3, if is_leap(g) { 21 } else { 22 });
    let gregorian = if start(gregorian) <= days { gregorian } else { gregorian - 1 };
    let first = 30 + i64::from(is_leap(gregorian));
    let month_start = |m: i64| match m {
        0 => 0,
        1..=6 => first + 31 * (m - 1),
        _ => first + 31 * 5 + 30 * (m - 6),
    };
    in_year(days, gregorian - 78, start(gregorian), month_start, 12)
}

/// The years begin at the equinox as seen in Iran. For the years 1178 to 1501
/// (1799 to 2123) that is the same as 8 leap years in 33.
fn persian(days: i64) -> Option<Fields> {
    const EPOCH: i64 = 1_948_320 - UNIX_EPOCH;
    let start = |year: i64| EPOCH + 365 * (year - 1) + (8 * year + 21).div_euclid(33);
    let guess = (days - EPOCH).div_euclid(366) + 1;
    if !(1170..=1510).contains(&guess) {
        return None;
    }
    let year = (guess..guess + 8).rev().find(|y| start(*y) <= days)?;
    if !(1178..=1501).contains(&year) {
        return None;
    }
    Some(in_year(days, year, start(year), |m| 31 * m - (m - 6).max(0), 12))
}

/// The first day of a Hebrew year.
fn hebrew_new_year(year: i64) -> i64 {
    const EPOCH: i64 = 347_998 - UNIX_EPOCH;
    let elapsed = |year: i64| {
        let months = (235 * year - 234).div_euclid(19);
        // The moon has 13753 parts more than 29 days, of 25920 in a day.
        let parts = 12_084 + 13_753 * months;
        let day = 29 * months + parts.div_euclid(25_920);
        // Never on a Sunday, Wednesday or Friday.
        day + i64::from((3 * (day + 1)).rem_euclid(7) < 3)
    };
    let day = elapsed(year);
    // No year has 356 or 382 days.
    let delay = if elapsed(year + 1) - day == 356 { 2 } else { i64::from(day - elapsed(year - 1) == 382) };
    EPOCH + day + delay
}

fn hebrew(days: i64) -> Option<Fields> {
    // 35975351 days are 98496 years on average.
    let guess = i128::from(days - hebrew_new_year(1)) * 98_496 / 35_975_351;
    let guess = i64::try_from(guess).ok()?;
    let year = (guess - 1..=guess + 2).rev().find(|y| hebrew_new_year(*y) <= days)?;
    let start = hebrew_new_year(year);
    let length = hebrew_new_year(year + 1) - start;
    let leap = length > 380;
    // Heshvan has 30 days in years of 355 and 385 days, Kislev has 29 in
    // those of 353 and 383.
    let mut lengths = vec![30, 29 + i64::from(length % 10 == 5), 30 - i64::from(length % 10 == 3), 29, 30];
    if leap {
        lengths.push(30);
    }
    lengths.extend([29, 30, 29, 30, 29, 30, 29]);
    let month_start = |m: i64| lengths.iter().take(m as usize).sum();
    let mut fields = in_year(days, year, start, month_start, lengths.len() as i64);
    // The names are those of a leap year, with "Adar" in the place of
    // "Adar II", which is the last one.
    if !leap && fields.month > 5 {
        fields.month_name += 1;
    } else if leap && fields.month == 7 {
        fields.month_name = 13;
    }
    Some(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Calendar; 10] = [
        Calendar::Gregorian,
        Calendar::Common,
        Calendar::Julian,
        Calendar::Buddhist,
        Calendar::Islamic,
        Calendar::Hebrew,
        Calendar::Persian,
        Calendar::Ethiopian,
        Calendar::Japanese,
        Calendar::Indian,
    ];

    fn on(calendar: Calendar, (y, m, d): (i64, u8, u8)) -> (i64, i64, i64) {
        let f = calendar.fields(days_from_civil(y, m, d)).unwrap();
        (f.year, f.month, f.day)
    }

    #[test]
    fn known_days() {
        assert_eq!(on(Calendar::Julian, (1582, 10, 15)), (1582, 10, 5));
        assert_eq!(on(Calendar::Julian, (1917, 11, 7)), (1917, 10, 25));
        assert_eq!(on(Calendar::Julian, (1900, 3, 13)), (1900, 2, 29));
        assert_eq!(on(Calendar::Julian, (1900, 3, 14)), (1900, 3, 1));
        assert_eq!(on(Calendar::Julian, (0, 12, 30)), (1, 1, 1));
        assert_eq!(on(Calendar::Islamic, (622, 7, 19)), (1, 1, 1));
        assert_eq!(on(Calendar::Islamic, (2024, 7, 8)), (1446, 1, 1));
        assert_eq!(on(Calendar::Hebrew, (2024, 10, 3)), (5785, 1, 1));
        assert_eq!(on(Calendar::Hebrew, (-3760, 9, 7)), (1, 1, 1));
        assert_eq!(on(Calendar::Persian, (2024, 3, 20)), (1403, 1, 1));
        assert_eq!(on(Calendar::Persian, (2025, 3, 20)), (1403, 12, 30));
        assert_eq!(on(Calendar::Ethiopian, (2023, 9, 12)), (2016, 1, 1));
        assert_eq!(on(Calendar::Ethiopian, (2023, 9, 11)), (2015, 13, 6));
        assert_eq!(on(Calendar::Indian, (2024, 3, 21)), (1946, 1, 1));
        assert_eq!(on(Calendar::Buddhist, (2024, 5, 6)), (2567, 5, 6));
        assert_eq!(on(Calendar::Japanese, (2019, 4, 30)), (31, 4, 30));
        assert_eq!(on(Calendar::Japanese, (2019, 5, 1)), (1, 5, 1));
        assert_eq!(on(Calendar::Japanese, (1873, 1, 1)), (6, 1, 1));
    }

    #[test]
    fn days_follow_each_other() {
        for calendar in ALL {
            let mut previous: Option<Fields> = None;
            // About 1600 to 2400.
            for days in -135_000..157_000 {
                let Some(f) = calendar.fields(days) else {
                    previous = None;
                    continue;
                };
                assert!(f.day >= 1 && f.day <= 31 && f.month_start == days - f.day + 1, "{calendar:?} {days} {f:?}");
                // Japanese eras also change within a month.
                if let Some(p) = previous.filter(|p| p.era == f.era) {
                    let next_day = f.day == p.day + 1 && (f.month, f.year_start) == (p.month, p.year_start);
                    let next_month = f.day == 1 && f.month == p.month + 1 && f.year == p.year;
                    let next_year = (f.day, f.month, f.year) == (1, 1, p.year + 1) && f.year_start == days;
                    assert!(next_day || next_month || next_year, "{calendar:?} {days} {p:?} {f:?}");
                }
                previous = Some(f);
            }
        }
    }

    #[test]
    fn limits() {
        for calendar in ALL {
            for days in [-74_000_000_000_000, -1_500_000, 0, 74_000_000_000_000] {
                if let Some(f) = calendar.fields(days) {
                    assert!(f.day >= 1 && f.month >= 1 && f.year_start <= days, "{calendar:?} {days} {f:?}");
                }
            }
        }
        assert!(Calendar::Japanese.fields(days_from_civil(1872, 12, 31)).is_none());
        assert!(Calendar::Persian.fields(days_from_civil(1700, 1, 1)).is_none());
        assert!(Calendar::Islamic.fields(days_from_civil(622, 7, 18)).is_none());
    }
}
