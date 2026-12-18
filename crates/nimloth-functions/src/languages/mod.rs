//! Names of months and days, number words and ordinals of the languages that
//! `fn:format-integer` and `fn:format-date` support (ADR 0018). The table is
//! generated from the Unicode CLDR; its rules for numbers are those of UTS #35
//! Part 3 ("Rule-Based Number Formatting").

#[rustfmt::skip]
mod table;

use table::LANGUAGES;

/// A full name and its usual abbreviations, the longest first.
pub(crate) struct Name {
    pub(crate) wide: &'static str,
    pub(crate) short: &'static [&'static str],
}

/// The smallest number a rule is for, the power of its radix that divides
/// numbers into quotient and remainder, and its text.
struct Rule(u64, u64, &'static str);

struct RuleSet {
    /// With `%`, or `%%` for sets that only other sets use.
    name: &'static str,
    rules: &'static [Rule],
}

/// Names of a calendar, which has a code in F&O.
pub(crate) struct CalendarNames {
    pub(crate) code: &'static str,
    /// Empty for those of the Gregorian calendar.
    pub(crate) months: &'static [Name],
    pub(crate) eras: &'static [&'static str],
}

pub(crate) struct Language {
    pub(crate) code: &'static str,
    /// From January.
    pub(crate) months: [Name; 12],
    /// From Monday.
    pub(crate) days: [Name; 7],
    /// Before and after noon.
    pub(crate) halves: [&'static str; 2],
    /// Before and after the year 1.
    pub(crate) eras: [&'static str; 2],
    /// The same without reference to Christ.
    pub(crate) common_eras: [&'static str; 2],
    calendars: &'static [CalendarNames],
    rule_sets: &'static [RuleSet],
}

/// Numbers from here on have no words in CLDR.
const LIMIT: u128 = 1_000_000_000_000_000_000;

/// Regions with the Portuguese of Portugal (`parentLocales` of CLDR).
const PORTUGUESE: [&str; 12] = ["ao", "ch", "cv", "fr", "gq", "gw", "lu", "mo", "mz", "pt", "st", "tl"];

/// The language of a tag such as `de-AT`, by its primary subtag. Only for
/// Portuguese the region matters, and `nb` is the same as `no`.
pub(crate) fn find(tag: &str) -> Option<&'static Language> {
    let tag = tag.trim().to_ascii_lowercase();
    let mut subtags = tag.split('-');
    let code = match subtags.next()? {
        "nb" => "no",
        // Extensions and private subtags follow a single character.
        "pt" if subtags.take_while(|s| s.len() > 1).any(|s| PORTUGUESE.contains(&s)) => "pt-pt",
        primary => primary,
    };
    LANGUAGES.binary_search_by(|l| l.code.cmp(code)).ok().map(|i| &LANGUAGES[i])
}

/// The language of the tag that the host chose as the default, or English.
pub(crate) fn default(tag: &str) -> &'static Language {
    find(tag).unwrap_or_else(english)
}

/// English, the default language unless the host chooses another one.
pub(crate) fn english() -> &'static Language {
    find("en").unwrap_or(&LANGUAGES[0])
}

impl Language {
    pub(crate) fn is_english(&self) -> bool {
        self.code == "en"
    }

    /// The names of the calendar with this code, if it has names of its own.
    pub(crate) fn calendar(&self, code: &str) -> Option<&'static CalendarNames> {
        self.calendars.iter().find(|c| c.code == code)
    }

    fn rule_set(&self, name: &str) -> Option<&'static RuleSet> {
        self.rule_sets.iter().find(|s| s.name == name)
    }

    /// The set of rules for words. `variant` is the text in parentheses of a
    /// format modifier (F&O §4.6.1): `%spellout-…` names a set of CLDR, and
    /// `-er` asks for the form whose word for 1 ends in `er`. If there is
    /// no such set, the usual one is taken.
    fn words_set(&self, ordinal: bool, variant: Option<&str>) -> Option<&'static RuleSet> {
        let variant = variant.map(str::trim);
        if let Some(set) = variant.and_then(|v| self.named_set(v, "%spellout-")) {
            return Some(set);
        }
        let usual = if ordinal {
            // In Danish and Swedish, one gender stands for both.
            ["", "-common", "-reale", "-masculine"]
                .iter()
                .find_map(|form| self.rule_set(&format!("%spellout-ordinal{form}")))
        } else {
            self.rule_set("%spellout-numbering")
        };
        let Some(ending) = variant.and_then(|v| v.strip_prefix('-')).filter(|e| !e.is_empty()) else { return usual };
        let forms = if ordinal { "%spellout-ordinal" } else { "%spellout-cardinal" };
        let others = self.rule_sets.iter().filter(|s| s.name.starts_with(forms));
        usual
            .into_iter()
            .chain(others)
            .find(|set| self.apply(set, 1, 0).is_some_and(|word| word.ends_with(ending)))
            .or(usual)
    }

    /// The public set `variant` with its first part replaced by `kind`.
    fn named_set(&self, variant: &str, kind: &str) -> Option<&'static RuleSet> {
        let rest = variant.strip_prefix("%spellout-").or_else(|| variant.strip_prefix("%digits-"))?;
        self.rule_set(&format!("{kind}{rest}"))
    }

    /// `n` in words, or `None` if it is too large.
    pub(crate) fn words(&self, n: u128, ordinal: bool, variant: Option<&str>) -> Option<String> {
        if n >= LIMIT {
            return None;
        }
        self.apply(self.words_set(ordinal, variant)?, u64::try_from(n).ok()?, 0)
    }

    /// What follows the decimal digits of a number to make it an ordinal
    /// number, such as `st`, `.` or `º`.
    pub(crate) fn ordinal_suffix(&self, digits: &str, variant: Option<&str>) -> String {
        // The last two digits decide, and whether the number has others.
        let n: u64 = match digits.get(digits.len().saturating_sub(3)..) {
            Some(last) if digits.len() > 3 => last.parse::<u64>().unwrap_or(0) + 1000,
            _ => digits.parse().unwrap_or(0),
        };
        let gender = || variant.and_then(|_| self.named_set(self.words_set(true, variant)?.name, "%digits-"));
        let set = variant.and_then(|v| self.named_set(v.trim(), "%digits-")).or_else(gender);
        set.or_else(|| self.rule_set("%digits-ordinal")).and_then(|s| self.apply(s, n, 0)).unwrap_or_default()
    }

    /// Formats `n` with a set of rules.
    fn apply(&self, set: &RuleSet, n: u64, depth: usize) -> Option<String> {
        // No number of CLDR needs more; the check only guards the recursion.
        if depth > 64 {
            return None;
        }
        let i = set.rules.partition_point(|r| r.0 <= n).checked_sub(1)?;
        let Rule(_, divisor, text) = set.rules[i];
        let mut out = String::new();
        // Text in brackets is for numbers that the divisor does not divide,
        // what follows a bar in them is for the others.
        match text.split_once('[').and_then(|(before, rest)| Some((before, rest.split_once(']')?))) {
            Some((before, (inner, after))) => {
                let (partial, whole) = inner.split_once('|').unwrap_or((inner, ""));
                self.expand(set, before, n, divisor, depth, &mut out)?;
                self.expand(set, if n % divisor == 0 { whole } else { partial }, n, divisor, depth, &mut out)?;
                self.expand(set, after, n, divisor, depth, &mut out)?;
            }
            None => self.expand(set, text, n, divisor, depth, &mut out)?,
        }
        Some(out)
    }

    /// Replaces `<…<` by the quotient, `>…>` by the remainder, `=…=` by the
    /// number itself and `$(…)$` by a form for the number.
    fn expand(&self, set: &RuleSet, text: &str, n: u64, divisor: u64, depth: usize, out: &mut String) -> Option<()> {
        let mut rest = text;
        while let Some(i) = rest.find(['<', '>', '=', '$']) {
            out.push_str(&rest[..i]);
            let mark = rest.as_bytes()[i];
            let after = &rest[i + 1..];
            if mark == b'$' {
                let (plural, tail) = after.split_once(")$")?;
                out.push_str(self.plural(plural, n / divisor)?);
                rest = tail;
                continue;
            }
            let (name, tail) = after.split_once(char::from(mark))?;
            rest = tail;
            let number = match mark {
                b'<' => n / divisor,
                b'>' => n % divisor,
                _ => n,
            };
            // The digits are formatted by the caller.
            if name.starts_with('#') {
                continue;
            }
            let other = if name.is_empty() { set } else { self.rule_set(name)? };
            out.push_str(&self.apply(other, number, depth + 1)?);
        }
        out.push_str(rest);
        Some(())
    }

    /// Chooses from `(cardinal,one{…}other{…}` by the plural rules for the
    /// languages of the table (`plurals.xml` and `ordinals.xml` of CLDR).
    fn plural<'a>(&self, choice: &'a str, n: u64) -> Option<&'a str> {
        let (kind, forms) = choice.split_once(',')?;
        let category = match (kind, self.code) {
            ("(cardinal", "fr" | "pt") if n <= 1 => "one{",
            ("(cardinal", _) if n == 1 => "one{",
            ("(cardinal", "pl") if matches!(n % 10, 2..=4) && !matches!(n % 100, 12..=14) => "few{",
            ("(ordinal", "fr") if n == 1 => "one{",
            ("(ordinal", "es") if matches!(n % 10, 1 | 3) && n % 100 != 11 => "one{",
            ("(ordinal", "sv") if matches!(n % 10, 1 | 2) && !matches!(n % 100, 11 | 12) => "one{",
            ("(ordinal", "en") if !matches!(n % 100, 11..=13) => match n % 10 {
                1 => "one{",
                2 => "two{",
                3 => "few{",
                _ => "other{",
            },
            _ => "other{",
        };
        // "other" stands for categories that are not there.
        let form = |category: &str| forms.find(category).map(|start| start + category.len());
        let start = form(category).or_else(|| form("other{"))?;
        forms[start..].split_once('}').map(|(form, _)| form)
    }
}
