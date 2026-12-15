//! Collations (F&O 3.1 §5.3).
//!
//! * the Unicode codepoint collation (§5.3.2);
//! * the HTML ASCII case-insensitive collation (§5.3.6);
//! * the UCA collation URI family (§5.3.4). Pegnix has no copy of the
//!   Default Unicode Collation Element Table, so with `fallback=yes` (the
//!   default) it uses the fallback the specification permits: a
//!   multi-level collation derived from canonical decomposition. Level 1
//!   compares base characters without case or accents (digits before
//!   letters), level 2 the combining marks, level 3 the case, level 4 the
//!   variable characters (with `alternate=shifted`), level 5 the code
//!   points. The parameters `strength`, `alternate`, `backwards`,
//!   `caseFirst`, `caseLevel` and `numeric` are honoured; `lang`,
//!   `version`, `maxVariable`, `reorder` and `normalization` are accepted
//!   and ignored. With `fallback=no` UCA URIs raise `FOCH0002`.

use std::cmp::Ordering;

use pegnix_xdm::{Error, Result, WorkBudget};

use crate::unicode::{self, NormalizationForm};

/// URI of the HTML ASCII case-insensitive collation.
pub(crate) const HTML_ASCII_CASE_INSENSITIVE: &str =
    "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";

/// Prefix of UCA collation URIs.
const UCA: &str = "http://www.w3.org/2013/collation/UCA";

/// Separators used in sort keys: below any character of a unit key.
const UNIT_END: char = '\u{2}';
const LEVEL_END: char = '\u{1}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Alternate {
    NonIgnorable,
    Shifted,
    Blanked,
}

/// Parameters of a UCA collation URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UcaParams {
    strength: u8,
    alternate: Alternate,
    backwards: bool,
    upper_first: bool,
    case_level: bool,
    numeric: bool,
}

/// A collation (F&O 3.1 §5.3): the codepoint collation, the HTML ASCII
/// case-insensitive collation or a UCA collation (see the module
/// documentation for the UCA fallback Pegnix provides).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Collation {
    /// The Unicode codepoint collation.
    Codepoint,
    /// The HTML ASCII case-insensitive collation.
    HtmlAsciiCaseInsensitive,
    /// A UCA collation (fallback implementation).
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

/// One collation element: a base character with its marks, or a run of
/// digits with `numeric=yes`, and the byte range it came from.
struct Unit {
    primary: String,
    secondary: String,
    upper: bool,
    variable: bool,
    identity: String,
    start: usize,
    end: usize,
}

fn is_variable(c: char) -> bool {
    let gc = unicode::general_category(c);
    gc.starts_with('P') || gc.starts_with('Z') || gc == "Cc"
}

impl UcaParams {
    /// Parses the query part of a UCA URI (`name=value;...`).
    fn parse(query: &str) -> Result<UcaParams> {
        let mut p = UcaParams {
            strength: 3,
            alternate: Alternate::NonIgnorable,
            backwards: false,
            upper_first: false,
            case_level: false,
            numeric: false,
        };
        let mut fallback = true;
        let mut invalid = false;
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
                    "upper" => p.upper_first = true,
                    "lower" => p.upper_first = false,
                    _ => invalid = true,
                },
                "lang" | "version" | "maxVariable" | "reorder" | "normalization" => {}
                _ => invalid = true,
            }
        }
        // Pegnix cannot provide the exact DUCET ordering, nor honour
        // invalid parameters, without falling back.
        if !fallback {
            return Err(Error::new("FOCH0002", "UCA collations are only supported with fallback=yes"));
        }
        let _ = invalid;
        Ok(p)
    }

    fn units(&self, s: &str) -> Vec<Unit> {
        let mut units: Vec<Unit> = Vec::new();
        let mut chars = s.char_indices().peekable();
        while let Some((start, c)) = chars.next() {
            let end = chars.peek().map_or(s.len(), |(i, _)| *i);
            if self.numeric && c.is_ascii_digit() {
                // A run of digits compares by numeric value.
                let mut digits = String::from(c);
                let mut end = end;
                while let Some((_, d)) = chars.peek().copied().filter(|(_, d)| d.is_ascii_digit()) {
                    chars.next();
                    digits.push(d);
                    end = chars.peek().map_or(s.len(), |(i, _)| *i);
                }
                let trimmed = digits.trim_start_matches('0');
                let trimmed = if trimmed.is_empty() { "0" } else { trimmed };
                let primary = format!("0{}{trimmed}", char::from_u32(0x30 + trimmed.len() as u32).unwrap_or('9'));
                units.push(Unit {
                    primary,
                    secondary: String::new(),
                    upper: false,
                    variable: false,
                    identity: digits,
                    start,
                    end,
                });
                continue;
            }
            // Compatibility characters sort like their decompositions
            // (a ligature like its letters), differing at level 3.
            let decomposed = unicode::normalize(&c.to_string(), NormalizationForm::Nfkd);
            let compat = decomposed != unicode::normalize(&c.to_string(), NormalizationForm::Nfd);
            for d in decomposed.chars() {
                let gc = unicode::general_category(d);
                if gc == "Mn" || gc == "Me" || gc == "Mc" {
                    // A combining mark belongs to the preceding unit.
                    match units.last_mut() {
                        Some(u) if u.end == start || u.start == start => {
                            u.secondary.push(d);
                            u.identity.push(d);
                            u.end = end;
                        }
                        _ => units.push(Unit {
                            primary: String::new(),
                            secondary: d.to_string(),
                            upper: false,
                            variable: false,
                            identity: d.to_string(),
                            start,
                            end,
                        }),
                    }
                    continue;
                }
                if gc == "Cf" {
                    continue;
                }
                // Sharp s expands to "ss" (as in the DUCET); expansions give
                // one unit per character, marked as different at level 3.
                let (lower, expanded): (Vec<char>, bool) = match d {
                    'ß' | 'ẞ' => (vec!['s', 's'], true),
                    d => (d.to_lowercase().collect(), false),
                };
                let (last, init) = match lower.split_last() {
                    Some((l, i)) => (*l, i.to_vec()),
                    None => continue,
                };
                for ch in init {
                    units.push(Unit {
                        upper: true,
                        primary: ch.to_string(),
                        secondary: String::new(),
                        variable: false,
                        identity: d.to_string(),
                        start,
                        end,
                    });
                }
                units.push(Unit {
                    upper: d.is_uppercase() || compat || expanded,
                    primary: last.to_string(),
                    secondary: String::new(),
                    variable: is_variable(d),
                    identity: d.to_string(),
                    start,
                    end,
                });
            }
        }
        units
    }

    /// Whether a unit is ignored at levels 1 to 3.
    fn ignorable(&self, u: &Unit) -> bool {
        u.primary.is_empty() && u.secondary.is_empty() || (u.variable && self.alternate != Alternate::NonIgnorable)
    }

    fn sort_key(&self, s: &str) -> String {
        let units = self.units(s);
        let kept: Vec<&Unit> = units.iter().filter(|u| !self.ignorable(u)).collect();
        let mut key = String::new();
        for u in &kept {
            key.push_str(&u.primary);
            key.push(UNIT_END);
        }
        key.push(LEVEL_END);
        let case = |u: &Unit| if u.upper == self.upper_first { 'a' } else { 'b' };
        if self.case_level && self.strength < 3 {
            kept.iter().for_each(|u| key.push(case(u)));
            key.push(LEVEL_END);
        }
        if self.strength >= 2 {
            let mut secondary: Vec<&Unit> = kept.clone();
            if self.backwards {
                secondary.reverse();
            }
            for u in secondary {
                key.push_str(&u.secondary);
                key.push(UNIT_END);
            }
            key.push(LEVEL_END);
        }
        if self.strength >= 3 {
            kept.iter().for_each(|u| key.push(case(u)));
            key.push(LEVEL_END);
        }
        if self.strength >= 4 && self.alternate == Alternate::Shifted {
            for u in &units {
                if u.variable {
                    key.push_str(&u.identity);
                } else {
                    key.push('\u{10FFFF}');
                }
                key.push(UNIT_END);
            }
            key.push(LEVEL_END);
        }
        if self.strength >= 5 {
            key.push_str(&unicode::normalize(s, NormalizationForm::Nfd));
        }
        key
    }

    /// The units used for substring matching: their keys up to the
    /// strength (variable units dropped when they are ignorable).
    fn match_units(&self, s: &str) -> Vec<(String, usize, usize)> {
        self.units(s)
            .into_iter()
            .filter(|u| !self.ignorable(u))
            .map(|u| {
                let mut k = u.primary.clone();
                if self.strength >= 2 {
                    k.push(UNIT_END);
                    k.push_str(&u.secondary);
                }
                if self.strength >= 3 || self.case_level {
                    k.push(if u.upper { 'U' } else { 'L' });
                }
                (k, u.start, u.end)
            })
            .collect()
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

    /// Matching units (key, start byte, end byte) for the substring
    /// functions.
    fn match_units(&self, s: &str) -> Vec<(String, usize, usize)> {
        match self {
            Collation::Uca(p) => p.match_units(s),
            _ => {
                let mut out = Vec::with_capacity(s.len());
                let mut it = s.char_indices().peekable();
                while let Some((i, c)) = it.next() {
                    let end = it.peek().map_or(s.len(), |(j, _)| *j);
                    let k = if *self == Collation::HtmlAsciiCaseInsensitive { c.to_ascii_lowercase() } else { c };
                    out.push((k.to_string(), i, end));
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
            while k > 0 && n[i].0 != n[k].0 {
                k = failure[k - 1];
            }
            if n[i].0 == n[k].0 {
                k += 1;
            }
            failure[i] = k;
        }
        let mut k = 0;
        for (i, unit) in h.iter().enumerate() {
            while k > 0 && unit.0 != n[k].0 {
                k = failure[k - 1];
            }
            if unit.0 == n[k].0 {
                k += 1;
            }
            if k == n.len() {
                return Some((h[i + 1 - k].1, unit.2));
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
        n.len() <= h.len() && h.iter().zip(&n).all(|(a, b)| a.0 == b.0)
    }

    /// Whether `haystack` ends with `needle` under the collation.
    pub(crate) fn ends_with(&self, haystack: &str, needle: &str) -> bool {
        if *self == Collation::Codepoint {
            return haystack.ends_with(needle);
        }
        let h = self.match_units(haystack);
        let n = self.match_units(needle);
        n.len() <= h.len() && h[h.len() - n.len()..].iter().zip(&n).all(|(a, b)| a.0 == b.0)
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
        assert!(by_uri(&format!("{UCA}?fallback=no"), "").is_err());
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
    }
}
