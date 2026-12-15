//! Collations (F&O 3.1 §5.3).
//!
//! * the Unicode codepoint collation (§5.3.2);
//! * the HTML ASCII case-insensitive collation (§5.3.6);
//! * the UCA collation URI family (§5.3.4): the Unicode Collation Algorithm
//!   with the Default Unicode Collation Element Table (module `uca`). The
//!   parameters `strength`, `maxVariable`, `alternate`, `backwards`,
//!   `caseLevel`, `caseFirst`, `numeric`, `lang` and `reorder` are honoured
//!   (module `tailoring` for the last two). Strings are always normalized.
//!   What is not supported is ignored with `fallback=yes` (the default), and
//!   raises `FOCH0002` with `fallback=no`.

use std::cmp::Ordering;

use pegnix_xdm::{Error, Result, WorkBudget};

use crate::tailoring::{Order, Reordering, Tailoring};
use crate::uca::{self, Alternate, Element};
use crate::unicode::{self, NormalizationForm, ducet};

/// URI of the HTML ASCII case-insensitive collation.
pub(crate) const HTML_ASCII_CASE_INSENSITIVE: &str =
    "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";

/// Prefix of UCA collation URIs.
const UCA: &str = "http://www.w3.org/2013/collation/UCA";

/// Parameters of a UCA collation URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UcaParams {
    strength: u8,
    alternate: Alternate,
    /// The last primary weight of variable elements.
    last_variable: u16,
    backwards: bool,
    /// Whether uppercase comes first, if `caseFirst` says so.
    upper_first: Option<bool>,
    case_level: bool,
    numeric: bool,
    /// The rules of the language, if its order is not that of the table.
    tailoring: Option<&'static Tailoring>,
    reorder: Option<Reordering>,
}

/// A collation (F&O 3.1 §5.3): the codepoint collation, the HTML ASCII
/// case-insensitive collation or a UCA collation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Collation {
    /// The Unicode codepoint collation.
    Codepoint,
    /// The HTML ASCII case-insensitive collation.
    HtmlAsciiCaseInsensitive,
    /// A UCA collation.
    Uca(UcaParams),
}

impl Collation {
    /// The collation identified by an absolute collation URI (`FOCH0002`
    /// if it is not supported).
    pub fn from_uri(uri: &str) -> Result<Collation> {
        by_uri(uri, pegnix_xdm::namespaces::CODEPOINT_COLLATION)
    }

    /// Compares two strings under the collation.
    pub fn compare_strings(&self, a: &str, b: &str) -> Ordering {
        self.compare(a, b)
    }
}

/// A part of a string for the substring functions: the elements of a base
/// character with its marks, or one ignorable character.
struct Unit {
    /// Two units match if these are the same.
    key: String,
    start: usize,
    end: usize,
}

/// Appends a weight. Comparing such characters compares the weights.
fn push_weight(key: &mut String, weight: u64) {
    // 0 is the end of a level.
    let code = u32::from(uca::root(weight)) + 1;
    // Skip the surrogates.
    key.extend(char::from_u32(if code < 0xD800 { code } else { code + 0x800 }));
    // What was put after a weight of the table comes after that weight with
    // whatever follows it. These characters are greater than all of the above.
    let place = uca::place(weight) as u32;
    if place != 0 {
        key.extend(char::from_u32(0x2_0000 + place));
    }
}

/// Below every weight.
const LEVEL_END: char = '\0';

/// Whether the version of the table is at least `wanted` (`6.2`), `None` if
/// that is no version.
fn has_version(wanted: &str) -> Option<bool> {
    let parse = |v: &str| v.split('.').map(|n| n.parse::<u32>().ok()).collect::<Option<Vec<u32>>>();
    Some(parse(ducet::VERSION)? >= parse(wanted)?)
}

impl UcaParams {
    /// Parses the query part of a UCA URI (`name=value;...`).
    fn parse(query: &str) -> Result<UcaParams> {
        let mut p = UcaParams {
            strength: 3,
            alternate: Alternate::NonIgnorable,
            last_variable: ducet::SYMBOL - 1,
            backwards: false,
            upper_first: None,
            case_level: false,
            numeric: false,
            tailoring: None,
            reorder: None,
        };
        let mut fallback = true;
        let mut invalid = false;
        // The language comes first: parameters take precedence over its settings.
        for tag in query.split(';').filter_map(|s| s.strip_prefix("lang=")) {
            let (order, exact) = Order::find(tag);
            invalid |= !exact;
            p.tailoring = order.tailoring();
        }
        if let Some(settings) = p.tailoring.map(|t| &t.settings) {
            p.strength = settings.strength.unwrap_or(p.strength);
            p.alternate = settings.alternate.unwrap_or(p.alternate);
            p.backwards = settings.backwards.unwrap_or(p.backwards);
            p.case_level = settings.case_level.unwrap_or(p.case_level);
            p.upper_first = settings.upper_first.unwrap_or(p.upper_first);
            p.reorder.clone_from(&settings.reorder);
        }
        for part in query.split(';').filter(|s| !s.is_empty()) {
            let Some((name, value)) = part.split_once('=') else {
                invalid = true;
                continue;
            };
            let yes_no = |v: &str| match v {
                "yes" => Some(true),
                "no" => Some(false),
                _ => None,
            };
            match name {
                "fallback" => match yes_no(value) {
                    Some(f) => fallback = f,
                    None => invalid = true,
                },
                "strength" => match value {
                    "primary" | "1" => p.strength = 1,
                    "secondary" | "2" => p.strength = 2,
                    "tertiary" | "3" => p.strength = 3,
                    "quaternary" | "4" => p.strength = 4,
                    "identical" | "5" => p.strength = 5,
                    _ => invalid = true,
                },
                "alternate" => match value {
                    "non-ignorable" => p.alternate = Alternate::NonIgnorable,
                    "shifted" => p.alternate = Alternate::Shifted,
                    "blanked" => p.alternate = Alternate::Blanked,
                    _ => invalid = true,
                },
                "backwards" => {
                    p.backwards = yes_no(value).unwrap_or_else(|| {
                        invalid = true;
                        false
                    })
                }
                "caseLevel" => {
                    p.case_level = yes_no(value).unwrap_or_else(|| {
                        invalid = true;
                        false
                    })
                }
                "numeric" => {
                    p.numeric = yes_no(value).unwrap_or_else(|| {
                        invalid = true;
                        false
                    })
                }
                "caseFirst" => match value {
                    "upper" => p.upper_first = Some(true),
                    "lower" => p.upper_first = Some(false),
                    _ => invalid = true,
                },
                "maxVariable" => match value {
                    "space" => p.last_variable = ducet::PUNCTUATION - 1,
                    "punct" => p.last_variable = ducet::SYMBOL - 1,
                    "symbol" => p.last_variable = ducet::LAST_SYMBOL,
                    "currency" => p.last_variable = ducet::DIGIT - 1,
                    _ => invalid = true,
                },
                "lang" => {}
                "version" => invalid |= has_version(value) != Some(true),
                "normalization" => invalid |= yes_no(value).is_none(),
                "reorder" => match Reordering::new(value.split(',').map(str::trim)) {
                    Some(reorder) => p.reorder = Some(reorder),
                    None => invalid = true,
                },
                _ => invalid = true,
            }
        }
        if invalid && !fallback {
            let message = format!("no collation has exactly the properties '{query}', and fallback=no");
            return Err(Error::new("FOCH0002", message));
        }
        Ok(p)
    }

    fn elements(&self, s: &str) -> Vec<Element> {
        let mut elements = uca::elements(s, self.numeric, self.tailoring);
        uca::alternate(&mut elements, self.alternate, self.last_variable);
        elements
    }

    /// Whether the fourth level counts.
    fn quaternary(&self) -> bool {
        self.strength >= 4 && (self.alternate == Alternate::Shifted || self.tailoring.is_some_and(|t| t.quaternary))
    }

    /// The weight of the first level, in the order of scripts.
    fn primary_weight(&self, e: &Element, weight: u64) -> u64 {
        match &self.reorder {
            Some(reorder) if !e.continued => reorder.apply(weight),
            _ => weight,
        }
    }

    /// The weight of the third level, with the case before everything else
    /// if `caseFirst` was given.
    fn tertiary_weight(&self, e: &Element) -> u64 {
        let case = match self.upper_first {
            None => 0,
            // Marks that only this level distinguishes stay after all others.
            Some(_) if e.primary == 0 && e.secondary == 0 => 3,
            Some(first) => {
                if first {
                    2 - e.case
                } else {
                    e.case
                }
            }
        };
        // Those of the table are less than 32.
        e.tertiary + uca::weight(u16::from(case) * 0x20)
    }

    /// The weight of the case level.
    fn case_weight(&self, e: &Element) -> u64 {
        uca::weight(u16::from(if self.upper_first == Some(true) { 2 - e.case } else { e.case }))
    }

    /// The sort key (UTS #10 §7.3).
    fn sort_key(&self, s: &str) -> String {
        let elements = self.elements(s);
        let mut key = String::with_capacity(elements.len() * 5);
        let mut level = |weights: &mut dyn Iterator<Item = u64>| {
            weights.for_each(|w| push_weight(&mut key, w));
            key.push(LEVEL_END);
        };
        level(&mut elements.iter().filter(|e| e.primary != 0).map(|e| self.primary_weight(e, e.primary)));
        if self.strength >= 2 {
            let mut weights = elements.iter().map(|e| e.secondary).filter(|w| *w != 0);
            if self.backwards { level(&mut weights.rev()) } else { level(&mut weights) }
        }
        if self.case_level {
            let letters = elements.iter().filter(|e| e.primary != 0 && !e.continued);
            level(&mut letters.map(|e| self.case_weight(e)));
        }
        if self.strength >= 3 {
            let kept = elements.iter().filter(|e| e.tertiary != 0);
            level(&mut kept.map(|e| self.tertiary_weight(e)));
        }
        if self.quaternary() {
            let kept = elements.iter().filter(|e| !e.continued && e.quaternary != 0);
            level(&mut kept.map(|e| self.primary_weight(e, e.quaternary)));
        }
        if self.strength >= 5 {
            key.push_str(&unicode::normalize(s, NormalizationForm::Nfd));
        }
        key
    }

    /// The units used for the substring functions. Units are only equal if
    /// they are equal up to the strength; ignorable ones are left out.
    fn match_units(&self, s: &str) -> Vec<Unit> {
        let mut units: Vec<Unit> = Vec::new();
        // The weights of the open unit, by level.
        let mut weights: [String; 5] = Default::default();
        let close = |weights: &mut [String; 5], unit: Option<&mut Unit>| {
            if let Some(unit) = unit {
                for level in weights.iter() {
                    unit.key.push_str(level);
                    unit.key.push(LEVEL_END);
                }
            }
            weights.iter_mut().for_each(String::clear);
        };
        // The start of the input that was added to a key.
        let mut identified = None;
        for e in self.elements(s) {
            let variable =
                e.primary == 0 && e.quaternary != 0 && uca::root(e.quaternary) != 0xFFFF && self.quaternary();
            let identify = self.strength >= 5 && identified != Some(e.start);
            let mark = e.primary == 0
                && (e.secondary != 0 && self.strength >= 2 || e.tertiary != 0 && self.strength >= 3 || identify);
            let extends = e.secondary != 0 || e.tertiary != 0 || e.continued;
            if (e.primary != 0 && !e.continued) || variable || (mark && !(extends && !units.is_empty())) {
                close(&mut weights, units.last_mut());
                units.push(Unit { key: String::new(), start: e.start, end: e.end });
            } else if extends {
                // A mark belongs to its character, even if it does not count.
                if let Some(unit) = units.last_mut() {
                    unit.end = unit.end.max(e.end);
                }
            }
            let [first, second, third, fourth, fifth] = &mut weights;
            if e.primary != 0 {
                push_weight(first, e.primary);
            }
            if e.secondary != 0 && self.strength >= 2 {
                push_weight(second, e.secondary);
            }
            if e.tertiary != 0 && self.strength >= 3 {
                push_weight(third, self.tertiary_weight(&e));
            } else if self.case_level && e.primary != 0 && !e.continued {
                push_weight(third, self.case_weight(&e));
            }
            if self.quaternary() && e.quaternary != 0 && !e.continued {
                push_weight(fourth, e.quaternary);
            }
            if identify {
                identified = Some(e.start);
                fifth.push_str(&unicode::normalize(s.get(e.start..e.end).unwrap_or_default(), NormalizationForm::Nfd));
            }
        }
        close(&mut weights, units.last_mut());
        units
    }
}

/// Resolves a collation URI (already made absolute).
pub(crate) fn by_uri(uri: &str, default: &str) -> Result<Collation> {
    if uri == pegnix_xdm::namespaces::CODEPOINT_COLLATION
        || (uri == default && default == pegnix_xdm::namespaces::CODEPOINT_COLLATION)
    {
        return Ok(Collation::Codepoint);
    }
    if uri == HTML_ASCII_CASE_INSENSITIVE {
        return Ok(Collation::HtmlAsciiCaseInsensitive);
    }
    if let Some(rest) = uri.strip_prefix(UCA) {
        let query = match rest {
            "" => "",
            r => r.strip_prefix('?').ok_or_else(|| Error::new("FOCH0002", format!("unsupported collation '{uri}'")))?,
        };
        return Ok(Collation::Uca(UcaParams::parse(query)?));
    }
    Err(Error::new("FOCH0002", format!("unsupported collation '{uri}'")))
}

impl Collation {
    /// Takes the steps for folding `bytes` bytes of text from `budget`. Call
    /// this before every comparison: keys are computed from the whole
    /// strings, even if they differ at the start.
    pub fn charge(&self, bytes: usize, budget: &WorkBudget) -> Result<()> {
        match self {
            Collation::Codepoint => Ok(()),
            Collation::HtmlAsciiCaseInsensitive => budget.spend_text(bytes),
            // Every character is decomposed and looked up in tables.
            Collation::Uca(_) => budget.spend_items(bytes / 4),
        }
    }

    /// A key such that comparing keys by code point compares the strings
    /// under the collation (equal keys mean equal strings).
    pub(crate) fn key<'a>(&self, s: &'a str) -> std::borrow::Cow<'a, str> {
        match self {
            Collation::Codepoint => std::borrow::Cow::Borrowed(s),
            Collation::HtmlAsciiCaseInsensitive => std::borrow::Cow::Owned(s.to_ascii_lowercase()),
            Collation::Uca(p) => std::borrow::Cow::Owned(p.sort_key(s)),
        }
    }

    /// Compares two strings.
    pub(crate) fn compare(&self, a: &str, b: &str) -> Ordering {
        match self {
            Collation::Codepoint => a.cmp(b),
            _ => self.key(a).cmp(&self.key(b)),
        }
    }

    /// Whether two strings are equal under the collation.
    pub(crate) fn equal(&self, a: &str, b: &str) -> bool {
        self.compare(a, b) == Ordering::Equal
    }

    /// The units for the substring functions.
    fn match_units(&self, s: &str) -> Vec<Unit> {
        match self {
            Collation::Uca(p) => p.match_units(s),
            _ => {
                let mut out = Vec::with_capacity(s.len());
                let mut it = s.char_indices().peekable();
                while let Some((i, c)) = it.next() {
                    let end = it.peek().map_or(s.len(), |(j, _)| *j);
                    let k = if *self == Collation::HtmlAsciiCaseInsensitive { c.to_ascii_lowercase() } else { c };
                    out.push(Unit { key: k.to_string(), start: i, end });
                }
                out
            }
        }
    }

    /// The first match of `needle` in `haystack`: the byte ranges of the
    /// matched input (start of first unit, end of last unit). An empty
    /// (or entirely ignorable) needle matches at the start.
    pub(crate) fn find(&self, haystack: &str, needle: &str) -> Option<(usize, usize)> {
        if *self == Collation::Codepoint {
            return haystack.find(needle).map(|i| (i, i + needle.len()));
        }
        let h = self.match_units(haystack);
        let n = self.match_units(needle);
        if n.is_empty() {
            return Some((0, 0));
        }
        // Knuth–Morris–Pratt: linear also for repetitive strings.
        let mut failure = vec![0usize; n.len()];
        let mut k = 0;
        for i in 1..n.len() {
            while k > 0 && n[i].key != n[k].key {
                k = failure[k - 1];
            }
            if n[i].key == n[k].key {
                k += 1;
            }
            failure[i] = k;
        }
        let mut k = 0;
        for (i, unit) in h.iter().enumerate() {
            while k > 0 && unit.key != n[k].key {
                k = failure[k - 1];
            }
            if unit.key == n[k].key {
                k += 1;
            }
            if k == n.len() {
                return Some((h[i + 1 - k].start, unit.end));
            }
        }
        None
    }

    /// Whether `haystack` starts with `needle` under the collation.
    pub(crate) fn starts_with(&self, haystack: &str, needle: &str) -> bool {
        if *self == Collation::Codepoint {
            return haystack.starts_with(needle);
        }
        let h = self.match_units(haystack);
        let n = self.match_units(needle);
        n.len() <= h.len() && h.iter().zip(&n).all(|(a, b)| a.key == b.key)
    }

    /// Whether `haystack` ends with `needle` under the collation.
    pub(crate) fn ends_with(&self, haystack: &str, needle: &str) -> bool {
        if *self == Collation::Codepoint {
            return haystack.ends_with(needle);
        }
        let h = self.match_units(haystack);
        let n = self.match_units(needle);
        n.len() <= h.len() && h[h.len() - n.len()..].iter().zip(&n).all(|(a, b)| a.key == b.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uca(q: &str) -> Collation {
        by_uri(&format!("{UCA}?{q}"), "").unwrap()
    }

    #[test]
    fn strengths() {
        assert_eq!(uca("strength=primary").compare("database", "DÂTABASE"), Ordering::Equal);
        assert_ne!(uca("strength=secondary").compare("database", "DÂTABASE"), Ordering::Equal);
        assert_eq!(uca("strength=secondary").compare("database", "DATABASE"), Ordering::Equal);
        assert_ne!(uca("strength=tertiary").compare("database", "DATABASE"), Ordering::Equal);
        assert_eq!(uca("strength=primary").compare("a", "B"), Ordering::Less);
        assert_eq!(uca("").compare("a", "A"), Ordering::Less);
        assert_eq!(uca("caseFirst=upper").compare("a", "A"), Ordering::Greater);
        assert_eq!(uca("numeric=yes").compare("Chap2", "Chap10"), Ordering::Less);
        assert_eq!(uca("").compare("Chap2", "Chap10"), Ordering::Greater);
        assert_eq!(uca("alternate=shifted").compare("database", "data base"), Ordering::Equal);
    }

    /// Asserts that `words` are in strictly ascending order.
    #[track_caller]
    fn ascending(query: &str, words: &[&str]) {
        let c = uca(query);
        for (i, a) in words.iter().enumerate() {
            for (j, b) in words.iter().enumerate() {
                assert_eq!(c.compare(a, b), i.cmp(&j), "{query}: {a:?} {b:?}");
            }
        }
    }

    #[track_caller]
    fn same(query: &str, words: &[&str]) {
        let c = uca(query);
        for b in &words[1..] {
            assert_eq!(c.compare(words[0], b), Ordering::Equal, "{query}: {:?} {b:?}", words[0]);
        }
    }

    #[test]
    fn default_table() {
        // UTS #10 §1.1, §1.2 and Table 12.
        ascending("", &["cote", "coté", "côte", "côté"]);
        ascending("backwards=yes", &["cote", "côte", "coté", "côté"]);
        ascending("", &["role", "roles", "rule"]);
        ascending("", &["role", "rôle", "roles"]);
        ascending("", &["role", "Role", "rôle"]);
        ascending("", &[" ", "_", "-", ",", "!", "'", "(", "@", "&", "`", "+", "<", "¤", "$", "€", "0", "9", "a", "z"]);
        // Latin, Greek, Cyrillic, Hebrew, Arabic, Thai, Hangul, kana, Han.
        ascending("", &["z", "α", "ω", "а", "я", "א", "ب", "ก", "가", "힣", "あ", "ん", "一", "龥", "㐀", "\u{20000}"]);
        // Expansions and special letters.
        ascending("", &["ad", "ae", "æ", "af", "ʒ", "þ"]);
        ascending("", &["ss", "ß", "st", "th", "þ"]);
        // Canonically equivalent strings, also with marks in another order.
        same("strength=tertiary", &["Å", "A\u{30A}", "\u{212B}"]);
        same("strength=tertiary", &["\u{1E69}", "s\u{323}\u{307}", "s\u{307}\u{323}", "\u{1E61}\u{323}"]);
        same("strength=identical", &["각", "\u{1100}\u{1161}\u{11A8}"]);
        // Compatibility variants differ at the third level only.
        ascending("", &["a", "ａ", "ⓐ", "A", "ª"]);
        same("strength=secondary", &["a", "ａ", "A", "ª"]);
        // Ignorable characters.
        same("strength=tertiary", &["ab", "a\u{AD}b", "a\u{200D}b"]);
        ascending("strength=identical", &["ab", "a\u{AD}b"]);
    }

    #[test]
    fn contractions() {
        // Thai vowels are written before the consonant, and sort after it.
        ascending("", &["กา", "แก", "ขา", "แข"]);
        // Discontiguous: the mark between has a lower class and does not
        // block the contraction (UTS #10 §7.2, rule S2.1.1).
        same("strength=tertiary", &["\u{FB2}\u{F71}\u{F80}", "\u{FB2}\u{F81}"]);
        let c = uca("strength=primary");
        assert_eq!(c.compare("\u{438}\u{323}\u{306}", "\u{439}"), Ordering::Equal);
        assert_ne!(c.compare("\u{438}", "\u{439}"), Ordering::Equal);
        // Blocked by a mark of the same class.
        assert_ne!(c.compare("\u{438}\u{301}\u{306}", "\u{439}"), Ordering::Equal);
    }

    #[test]
    fn variable_elements() {
        // UTS #10 §4, Table 11.
        ascending("", &["de luge", "de-luge", "deluge", "demark"]);
        same("alternate=blanked", &["de luge", "de-luge", "deluge"]);
        same("alternate=shifted", &["de luge", "de-luge", "deluge"]);
        ascending("alternate=shifted;strength=quaternary", &["de luge", "de-luge", "deluge", "de Luge", "deLuge"]);
        // Marks after a variable character are ignored with it.
        same("alternate=shifted", &["a-\u{301}b", "ab"]);
        same("alternate=shifted;maxVariable=space", &["a b", "ab"]);
        ascending("alternate=shifted;maxVariable=space", &["a-b", "ab"]);
        ascending("alternate=shifted", &["a+b", "a$b", "ab"]);
        same("alternate=shifted;maxVariable=symbol", &["a+b", "ab"]);
        ascending("alternate=shifted;maxVariable=symbol", &["a$b", "ab"]);
        same("alternate=shifted;maxVariable=currency", &["a$b", "a+b", "a-b", "a b", "ab"]);
        ascending("alternate=shifted;maxVariable=currency", &["カ", "カー"]);
    }

    #[test]
    fn case_and_numbers() {
        ascending("", &["a", "A", "á", "Á"]);
        ascending("caseFirst=lower", &["a", "A", "á", "Á"]);
        ascending("caseFirst=upper", &["A", "a", "Á", "á"]);
        ascending("strength=primary;caseLevel=yes", &["a", "A", "b"]);
        same("strength=primary;caseLevel=yes", &["a", "á", "ａ"]);
        ascending("strength=primary;caseLevel=yes;caseFirst=upper", &["A", "a"]);
        ascending("numeric=yes", &["$", "0", "1", "2", "10", "11", "9999", "10000", "123456789012", "a"]);
        ascending("numeric=yes", &["a2b3", "a2b12", "a10", "a10b", "ab"]);
        same("numeric=yes", &["7", "007", "٧"]);
        ascending("numeric=yes;strength=identical", &["007", "7"]);
    }

    #[test]
    fn without_fallback() {
        let code = |q: &str| {
            by_uri(&format!("{UCA}?fallback=no;{q}"), "")
                .map_or_else(|e| e.code().local_name().to_owned(), |_| "ok".into())
        };
        for good in [
            "",
            "lang=en",
            "lang=de-AT",
            "lang=sv",
            "lang=nb",
            "lang=fr-CA",
            "lang=de-u-co-phonebk",
            "lang=es-u-co-trad",
            "lang=ja-u-co-search",
            "reorder=Grek,Latn",
            "reorder=digit,others,latn",
            "version=6.2",
            "version=18.0.0",
            "strength=quaternary;alternate=shifted;maxVariable=currency",
            "caseFirst=upper;caseLevel=yes;numeric=yes;backwards=no;normalization=yes",
        ] {
            assert_eq!(code(good), "ok", "{good}");
        }
        for bad in [
            "lang=xx",
            "lang=",
            "lang=sv-u-co-phonebk",
            "lang=sv-u-co-nothing",
            "lang=sv-u-kn-true",
            "version=99",
            "version=x",
            "reorder=Abcd",
            "reorder=Grek,grek",
            "reorder=",
            "strength=6",
            "maxVariable=letters",
            "unknown=1",
            "strength",
        ] {
            assert_eq!(code(bad), "FOCH0002", "{bad}");
            assert!(by_uri(&format!("{UCA}?{bad}"), "").is_ok(), "{bad}");
        }
    }

    #[test]
    fn languages() {
        ascending("lang=sv", &["a", "o", "z", "å", "ä", "ö"]);
        ascending("lang=sv-SE", &["z", "å"]);
        ascending("lang=de", &["a", "ä", "az", "o", "ö", "z"]);
        ascending("lang=de-u-co-phonebk", &["ad", "ae", "ä", "Ä", "af"]);
        ascending("lang=DE-u-co-phonebk", &["ad", "ä", "af"]);
        ascending("lang=da", &["Z", "z", "Æ", "æ", "Ø", "ø", "Å", "å"]);
        ascending("lang=da", &["zz", "aa"]);
        ascending("lang=nb", &["z", "æ", "ø", "å"]);
        ascending("lang=tr", &["h", "ı", "I", "i", "İ", "j"]);
        ascending("lang=lt", &["i", "y", "j"]);
        // Contractions.
        ascending("lang=es", &["cg", "ch", "ci", "n", "nz", "ñ", "o"]);
        ascending("lang=es-u-co-trad", &["cg", "cz", "ch", "Ch", "CH", "d", "lz", "ll", "m"]);
        ascending("lang=cs", &["hz", "ch", "i"]);
        ascending("lang=hu", &["cs", "ccs", "cst", "d"]);
        // French of Canada compares accents from the end.
        ascending("lang=fr", &["cote", "coté", "côte", "côté"]);
        ascending("lang=fr-CA", &["cote", "côte", "coté", "côté"]);
        // Punctuation is ignored in Thai; text before decides in Japanese.
        same("lang=th", &["ก-ข", "กข"]);
        ascending("lang=ja", &["カー", "カア"]);
        ascending("lang=ja;strength=quaternary", &["あ", "ア"]);
        same("lang=ja", &["あ", "ア"]);
        // Ideographs: by pronunciation, or by strokes.
        ascending("", &["一", "丁", "阿"]);
        ascending("lang=zh", &["阿", "丁", "一"]);
        ascending("lang=zh-TW", &["一", "丁", "阿"]);
        ascending("lang=zh-Hant", &["一", "人", "阿"]);
        // Unknown languages and kinds have the usual order.
        ascending("lang=xx", &["a", "å", "z"]);
        ascending("lang=sv-u-co-nothing", &["z", "å"]);
    }

    #[test]
    fn language_settings_are_defaults() {
        // The place of `lang` among the parameters makes no difference.
        ascending("caseFirst=lower;lang=da", &["a", "A"]);
        ascending("lang=da;caseFirst=lower", &["a", "A"]);
        ascending("backwards=no;lang=fr-CA", &["coté", "côte"]);
        ascending("alternate=non-ignorable;lang=th", &["ก-ข", "กข"]);
        ascending("lang=uk", &["я", "a"]);
        ascending("reorder=Latn;lang=uk", &["a", "я"]);
    }

    #[test]
    fn reordering() {
        ascending("", &["1", "a", "α", "я", "一"]);
        ascending("reorder=Grek,Latn", &[" ", "$", "1", "α", "a", "я", "一"]);
        ascending("reorder=Hani", &["1", "一", "a", "я"]);
        ascending("reorder=others,digit", &[" ", "$", "a", "я", "一", "1"]);
        ascending("reorder=others,Latn", &["1", "я", "一", "a", "z"]);
        // Groups that are not mentioned come first, if they are no scripts.
        ascending("reorder=digit,space", &["-", "$", "1", " ", "a"]);
        ascending("reorder=Cyrl;alternate=shifted;strength=quaternary", &["a b", "a-b", "ab"]);
        // The kana are one group.
        ascending("reorder=Hira", &["1", "あ", "カ", "a"]);
        // Unassigned characters stay last.
        ascending("reorder=others,Latn", &["z", "\u{50000}"]);
    }

    #[test]
    fn substrings_of_languages() {
        let c = uca("lang=cs;strength=primary");
        // `ch` is a letter, of which `c` is no part.
        assert_eq!(c.find("chci", "c"), Some((2, 3)));
        assert_eq!(c.find("a CH", "ch"), Some((2, 4)));
        assert!(!c.starts_with("chata", "c"));
        let c = uca("lang=de-u-co-phonebk;strength=primary");
        assert_eq!(c.find("Göthe", "oe"), Some((1, 3)));
        let c = uca("lang=sv;strength=primary");
        assert_eq!(c.find("Malmö", "o"), None);
        assert_eq!(c.find("Malmo\u{308}", "Ö"), Some((4, 7)));
    }

    #[test]
    fn long_runs_of_marks() {
        // Linear, also for marks that start contractions.
        for marks in ["\u{F71}", "\u{F71}\u{F72}", "\u{301}\u{323}", "\u{FB2}\u{F71}"] {
            for (query, count) in [("", 200_000), ("lang=vi", 50_000), ("lang=ar", 50_000), ("lang=bo", 50_000)] {
                let text = format!("a{}", marks.repeat(count));
                assert_eq!(uca(query).compare(&text, &format!("{text}b")), Ordering::Less);
            }
        }
    }

    #[test]
    fn substrings() {
        let c = uca("strength=primary");
        assert_eq!(c.find("dâtabase", "TAB"), Some((3, 6)));
        assert!(c.starts_with("Database", "dâ"));
        assert!(c.ends_with("database", "BASE"));
        let b = uca("alternate=blanked");
        assert!(b.find("abc-def", "c-d").is_some());
        assert!(b.find("abcdef", "c-d").is_some());
        // Marks belong to their character from the level on at which they count.
        let d = uca("strength=secondary");
        assert_eq!(d.find("côté", "o"), None);
        assert_eq!(d.find("côté", "O\u{302}"), Some((1, 3)));
        assert_eq!(c.find("co\u{302}te", "o"), Some((1, 4)));
        assert_eq!(uca("numeric=yes").find("a10", "1"), None);
        let e = uca("alternate=shifted;strength=quaternary");
        assert_eq!(e.find("a-b", "ab"), None);
        assert_eq!(e.find("xa-b", "a-b"), Some((1, 4)));
        assert_eq!(uca("strength=identical").find("xa\u{AD}b", "ab"), None);
        assert_eq!(uca("").find("xa\u{AD}b", "ab"), Some((1, 5)));
    }
}
