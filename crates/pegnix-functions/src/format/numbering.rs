//! Numbering sequences for `fn:format-integer` (F&O 3.1 §4.6) and the
//! numeric components of `fn:format-date` and friends (§9.8).

use pegnix_xdm::{Error, Result};

use crate::languages::Language;
use crate::unicode;

pub(crate) fn picture_error(message: impl Into<String>) -> Error {
    Error::new("FODF1310", message.into())
}

/// Letter case of words output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WordCase {
    Lower,
    Upper,
    Title,
}

/// A decimal digit pattern such as `#,##0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DigitPattern {
    /// The zero digit of the digit family.
    pub(crate) zero: char,
    /// Number of mandatory digits.
    pub(crate) mandatory: usize,
    /// Number of digit positions (mandatory and optional).
    pub(crate) width: usize,
    /// Grouping separators as (position counted from the right, character).
    pub(crate) separators: Vec<(usize, char)>,
}

/// A primary format token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Numbering {
    Decimal(DigitPattern),
    /// Bijective numbering over an alphabet: `a`..`z`, `aa`, `ab`...
    Alphabetic(&'static [char]),
    /// Characters for whole numbers (circled digits and similar).
    Symbols(&'static [Run]),
    Roman {
        upper: bool,
    },
    Words(WordCase),
    /// Chinese characters as in Japanese: `二千二十五`.
    Ideographic,
}

/// Numbers from `.0` on, `.1` of them, have consecutive characters from `.2`
/// on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run(u32, u32, char);

/// The sequences of characters for numbers, by the character for one.
const SYMBOLS: &[(char, &[Run])] = &[
    // Circled digits and numbers.
    ('\u{2460}', &[Run(0, 1, '\u{24EA}'), Run(1, 20, '\u{2460}'), Run(21, 15, '\u{3251}'), Run(36, 15, '\u{32B1}')]),
    // Parenthesized, with full stop, with comma.
    ('\u{2474}', &[Run(1, 20, '\u{2474}')]),
    ('\u{2488}', &[Run(0, 1, '\u{1F100}'), Run(1, 20, '\u{2488}')]),
    ('\u{1F102}', &[Run(0, 10, '\u{1F101}')]),
    // Double circled, negative circled, and the same without serifs.
    ('\u{24F5}', &[Run(1, 10, '\u{24F5}')]),
    ('\u{2776}', &[Run(0, 1, '\u{24FF}'), Run(1, 10, '\u{2776}'), Run(11, 10, '\u{24EB}')]),
    ('\u{2780}', &[Run(0, 1, '\u{1F10B}'), Run(1, 10, '\u{2780}')]),
    ('\u{278A}', &[Run(0, 1, '\u{1F10C}'), Run(1, 10, '\u{278A}')]),
    // Parenthesized and circled ideographs.
    ('\u{3220}', &[Run(1, 10, '\u{3220}')]),
    ('\u{3280}', &[Run(1, 10, '\u{3280}')]),
    // Aegean, Coptic epact, Rumi, Brahmi, Sinhala archaic, Mende Kikakui and
    // counting rods; the characters for tens follow those for units.
    ('\u{10107}', &[Run(1, 10, '\u{10107}')]),
    ('\u{102E1}', &[Run(1, 10, '\u{102E1}')]),
    ('\u{10E60}', &[Run(1, 10, '\u{10E60}')]),
    ('\u{11052}', &[Run(1, 10, '\u{11052}')]),
    ('\u{111E1}', &[Run(1, 10, '\u{111E1}')]),
    ('\u{1E8C7}', &[Run(1, 9, '\u{1E8C7}')]),
    ('\u{1D360}', &[Run(1, 9, '\u{1D360}')]),
];

const LATIN_LOWER: [char; 26] = [
    'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's', 't', 'u', 'v', 'w',
    'x', 'y', 'z',
];
const LATIN_UPPER: [char; 26] = [
    'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W',
    'X', 'Y', 'Z',
];
const GREEK_LOWER: [char; 24] = [
    'α', 'β', 'γ', 'δ', 'ε', 'ζ', 'η', 'θ', 'ι', 'κ', 'λ', 'μ', 'ν', 'ξ', 'ο', 'π', 'ρ', 'σ', 'τ', 'υ', 'φ', 'χ', 'ψ',
    'ω',
];
const GREEK_UPPER: [char; 24] = [
    'Α', 'Β', 'Γ', 'Δ', 'Ε', 'Ζ', 'Η', 'Θ', 'Ι', 'Κ', 'Λ', 'Μ', 'Ν', 'Ξ', 'Ο', 'Π', 'Ρ', 'Σ', 'Τ', 'Υ', 'Φ', 'Χ', 'Ψ',
    'Ω',
];

/// The zero of the decimal digit family containing `c`, if `c` is a
/// decimal digit (general category Nd).
pub(crate) fn digit_zero(c: char) -> Option<char> {
    if !unicode::is_decimal_digit(c) {
        return None;
    }
    // Decimal digits come in contiguous runs of whole families (0..9),
    // so the offset within the run modulo ten is the digit value.
    let mut start = u32::from(c);
    while start > 0 && char::from_u32(start - 1).is_some_and(unicode::is_decimal_digit) {
        start -= 1;
    }
    char::from_u32(u32::from(c) - (u32::from(c) - start) % 10)
}

/// Whether the token is a decimal digit pattern (it contains a digit).
fn contains_digit(token: &str) -> bool {
    token.chars().any(unicode::is_decimal_digit)
}

/// Parses a decimal-digit-pattern (§4.6.1 rules for the primary token).
pub(crate) fn digit_pattern(token: &str) -> Result<DigitPattern> {
    let mut zero: Option<char> = None;
    let mut mandatory = 0;
    let mut width = 0;
    let mut seen_mandatory = false;
    let mut separators = Vec::new();
    let mut last_was_separator = true;
    let chars: Vec<char> = token.chars().collect();
    for c in &chars {
        if *c == '#' {
            if seen_mandatory {
                return Err(picture_error("an optional digit sign cannot follow a mandatory digit"));
            }
            width += 1;
            last_was_separator = false;
        } else if let Some(z) = digit_zero(*c) {
            if zero.is_some_and(|existing| existing != z) {
                return Err(picture_error("digits in a picture must come from the same digit family"));
            }
            zero = Some(z);
            seen_mandatory = true;
            mandatory += 1;
            width += 1;
            last_was_separator = false;
        } else if c.is_alphanumeric() {
            return Err(picture_error(format!("invalid character '{c}' in a decimal digit pattern")));
        } else {
            if last_was_separator {
                return Err(picture_error("grouping separators must be between digits"));
            }
            separators.push((width, *c));
            last_was_separator = true;
        }
    }
    if last_was_separator {
        return Err(picture_error("a decimal digit pattern cannot end with a grouping separator"));
    }
    let zero = zero.ok_or_else(|| picture_error("a decimal digit pattern needs a mandatory digit"))?;
    // Convert positions to distances from the right end.
    let separators = separators.into_iter().map(|(p, c)| (width - p, c)).collect();
    Ok(DigitPattern { zero, mandatory, width, separators })
}

/// Parses a primary format token; unknown tokens fall back to `1`.
pub(crate) fn primary_token(token: &str) -> Result<Numbering> {
    if token.is_empty() {
        return Err(picture_error("the primary format token is empty"));
    }
    if contains_digit(token) {
        return Ok(Numbering::Decimal(digit_pattern(token)?));
    }
    let numbering = match token {
        "a" => Numbering::Alphabetic(&LATIN_LOWER),
        "A" => Numbering::Alphabetic(&LATIN_UPPER),
        "α" => Numbering::Alphabetic(&GREEK_LOWER),
        "Α" => Numbering::Alphabetic(&GREEK_UPPER),
        "i" => Numbering::Roman { upper: false },
        "I" => Numbering::Roman { upper: true },
        "w" => Numbering::Words(WordCase::Lower),
        "W" => Numbering::Words(WordCase::Upper),
        "Ww" => Numbering::Words(WordCase::Title),
        "一" => Numbering::Ideographic,
        _ => {
            let mut chars = token.chars();
            let one = chars.next().filter(|_| chars.next().is_none());
            match SYMBOLS.iter().find(|(c, _)| Some(*c) == one) {
                Some((_, runs)) => Numbering::Symbols(runs),
                None => Numbering::Decimal(DigitPattern { zero: '0', mandatory: 1, width: 1, separators: Vec::new() }),
            }
        }
    };
    Ok(numbering)
}

/// Formats the decimal digits `digits` (ASCII) with a digit pattern.
pub(crate) fn format_digits(digits: &str, pattern: &DigitPattern) -> String {
    let mut digits: Vec<char> = digits.chars().collect();
    if digits.len() < pattern.mandatory {
        digits.splice(0..0, vec!['0'; pattern.mandatory - digits.len()]);
    }
    let separators: std::collections::HashMap<usize, char> = pattern.separators.iter().copied().collect();
    let zero = u32::from(pattern.zero);
    let mapped: Vec<char> =
        digits.iter().map(|d| char::from_u32(zero + d.to_digit(10).unwrap_or(0)).unwrap_or(*d)).collect();
    // Regular grouping (§4.6.1): one separator character at every multiple
    // of the smallest position within the pattern.
    let regular = match pattern.separators.iter().map(|(p, _)| *p).min() {
        Some(g) if g > 0 => {
            let ch = pattern.separators[0].1;
            let regular = pattern.separators.iter().all(|(p, c)| p % g == 0 && *c == ch)
                && (1..).map(|k| k * g).take_while(|p| *p < pattern.width).all(|p| separators.contains_key(&p));
            regular.then_some((g, ch))
        }
        _ => None,
    };
    let n = mapped.len();
    let mut out = String::with_capacity(n * 2);
    for (i, c) in mapped.iter().enumerate() {
        let from_right = n - i;
        if i > 0 {
            let separator = match regular {
                Some((g, ch)) if from_right % g == 0 => Some(ch),
                Some(_) => None,
                None => separators.get(&from_right).copied(),
            };
            if let Some(s) = separator {
                out.push(s);
            }
        }
        out.push(*c);
    }
    out
}

fn alphabetic(mut n: u128, alphabet: &[char]) -> String {
    let base = alphabet.len() as u128;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(alphabet[(n % base) as usize]);
        n /= base;
    }
    out.iter().rev().collect()
}

fn roman(mut n: u128, upper: bool) -> String {
    const TABLE: [(u128, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (value, symbol) in TABLE {
        while n >= value {
            out.push_str(symbol);
            n -= value;
        }
    }
    if upper { out.to_uppercase() } else { out }
}

/// A number in Chinese characters as they are used in Japanese, or `None` if
/// it is too large. A one only stands before the powers of ten thousand.
fn ideographic(n: u128) -> Option<String> {
    const DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    const SCALES: [&str; 6] = ["", "万", "億", "兆", "京", "垓"];
    if n == 0 {
        return Some(DIGITS[0].to_string());
    }
    if n >= 10_u128.pow(24) {
        return None;
    }
    let mut out = String::new();
    for (i, scale) in SCALES.iter().enumerate().rev() {
        let group = n / 10_000_u128.pow(i as u32) % 10_000;
        for (power, sign) in [(1000, "千"), (100, "百"), (10, "十"), (1, "")] {
            let digit = (group / power % 10) as usize;
            if digit > 1 || digit == 1 && power == 1 {
                out.push(DIGITS[digit]);
            }
            if digit > 0 {
                out.push_str(sign);
            }
        }
        if group > 0 {
            out.push_str(scale);
        }
    }
    Some(out)
}

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
const SCALES: [&str; 7] = ["", "thousand", "million", "billion", "trillion", "quadrillion", "quintillion"];

/// `and` stands before the tens and ones, also if there is no hundred but
/// something larger (F&O 3.1 §4.6.1: "one hundred and twenty-three").
fn below_thousand(n: u128, last: bool, out: &mut Vec<String>) {
    let (h, rest) = (n / 100, n % 100);
    if h > 0 {
        out.push(ONES[h as usize].to_owned());
        out.push("hundred".to_owned());
    }
    if rest > 0 && (h > 0 || last && !out.is_empty()) {
        out.push("and".to_owned());
    }
    if rest >= 20 {
        let t = TENS[(rest / 10) as usize];
        out.push(if rest % 10 == 0 { t.to_owned() } else { format!("{t}-{}", ONES[(rest % 10) as usize]) });
    } else if rest > 0 {
        out.push(ONES[rest as usize].to_owned());
    }
}

/// English cardinal words, or `None` if the number is too large.
fn cardinal_words(n: u128) -> Option<Vec<String>> {
    if n == 0 {
        return Some(vec!["zero".to_owned()]);
    }
    let mut groups = Vec::new();
    let mut m = n;
    while m > 0 {
        groups.push(m % 1000);
        m /= 1000;
    }
    if groups.len() > SCALES.len() {
        return None;
    }
    let mut out = Vec::new();
    for (i, g) in groups.iter().enumerate().rev() {
        if *g == 0 {
            continue;
        }
        below_thousand(*g, i == 0, &mut out);
        if i > 0 {
            out.push(SCALES[i].to_owned());
        }
    }
    Some(out)
}

fn ordinal_word(word: &str) -> String {
    // The last hyphenated part carries the ordinal ending.
    if let Some((head, tail)) = word.rsplit_once('-') {
        return format!("{head}-{}", ordinal_word(tail));
    }
    match word {
        "one" => "first".to_owned(),
        "two" => "second".to_owned(),
        "three" => "third".to_owned(),
        "five" => "fifth".to_owned(),
        "eight" => "eighth".to_owned(),
        "nine" => "ninth".to_owned(),
        "twelve" => "twelfth".to_owned(),
        w if w.ends_with('y') => format!("{}ieth", &w[..w.len() - 1]),
        w => format!("{w}th"),
    }
}

fn capitalize(word: &str) -> String {
    word.split('-')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("-")
}

/// How numbers are written as words and as ordinal numbers.
#[derive(Clone, Copy)]
pub(crate) struct Style<'a> {
    pub(crate) language: &'static Language,
    pub(crate) ordinal: bool,
    /// The text in parentheses of the format modifier.
    pub(crate) variant: Option<&'a str>,
}

impl Style<'_> {
    /// The words for `n`, or `None` if it is too large.
    fn words(&self, n: u128, case: WordCase) -> Option<String> {
        let words = if self.language.is_english() && self.variant.is_none_or(|v| !v.trim().starts_with('%')) {
            // This knows larger numbers than the rules of the CLDR.
            let mut words = cardinal_words(n)?;
            if let (true, Some(last)) = (self.ordinal, words.last_mut()) {
                *last = ordinal_word(last);
            }
            words.join(" ")
        } else {
            self.language.words(n, self.ordinal, self.variant)?
        };
        Some(match case {
            WordCase::Lower => words.to_lowercase(),
            WordCase::Upper => words.to_uppercase(),
            WordCase::Title => {
                // The example of F&O 3.1 §9.8.5 is "Two Thousand and Two".
                let word = |w: &str| if w == "and" { w.to_owned() } else { capitalize(w) };
                words.split(' ').map(word).collect::<Vec<_>>().join(" ")
            }
        })
    }

    /// What follows the decimal digits of a number.
    pub(crate) fn suffix(&self, digits: &str) -> String {
        if self.ordinal { self.language.ordinal_suffix(digits, self.variant) } else { String::new() }
    }
}

/// Formats a non-negative number given by its decimal digits. Sequences
/// that cannot represent the number fall back to plain decimal digits.
pub(crate) fn format_unsigned(digits: &str, numbering: &Numbering, style: Style<'_>) -> String {
    let value: Option<u128> = digits.parse().ok();
    let fallback = || format!("{digits}{}", style.suffix(digits));
    match numbering {
        Numbering::Decimal(pattern) => format_digits(digits, pattern) + &style.suffix(digits),
        Numbering::Alphabetic(alphabet) => match value {
            Some(v) if v > 0 => alphabetic(v, alphabet),
            _ => fallback(),
        },
        Numbering::Symbols(runs) => {
            let value = value.and_then(|v| u32::try_from(v).ok());
            let symbol = value.and_then(|v| {
                let Run(first, _, symbol) = runs.iter().find(|r| v >= r.0 && v - r.0 < r.1)?;
                char::from_u32(u32::from(*symbol) + v - first)
            });
            symbol.map_or_else(fallback, String::from)
        }
        Numbering::Roman { upper } => match value {
            Some(v) if (1..5000).contains(&v) => roman(v, *upper),
            _ => fallback(),
        },
        Numbering::Ideographic => value.and_then(ideographic).unwrap_or_else(fallback),
        Numbering::Words(case) => value.and_then(|v| style.words(v, *case)).unwrap_or_else(fallback),
    }
}

/// A format modifier: `^([co](\(.+\))?)?[at]?$` (§4.6.1). Returns whether
/// the ordinal form was requested, and the text in parentheses.
pub(crate) fn format_modifier(modifier: &str) -> Result<(bool, Option<&str>)> {
    let bad = || picture_error(format!("invalid format modifier '{modifier}'"));
    let mut rest = modifier;
    let mut ordinal = false;
    let mut variant = None;
    if let Some(r) = rest.strip_prefix('o').or_else(|| rest.strip_prefix('c')) {
        ordinal = rest.starts_with('o');
        rest = r;
        if let Some(r) = rest.strip_prefix('(') {
            let close = r.rfind(')').ok_or_else(bad)?;
            if close == 0 {
                return Err(bad());
            }
            variant = Some(&r[..close]);
            rest = &r[close + 1..];
        }
    }
    match rest {
        "" | "a" | "t" => Ok((ordinal, variant)),
        _ => Err(bad()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(n: &str, token: &str, tag: &str, ordinal: bool, variant: Option<&str>) -> String {
        let language = crate::languages::find(tag).unwrap();
        format_unsigned(n, &primary_token(token).unwrap(), Style { language, ordinal, variant })
    }

    fn fmt(n: &str, token: &str) -> String {
        styled(n, token, "en", false, None)
    }

    /// The rules of the CLDR agree with the English words of this module,
    /// and every public rule of every language gives words.
    #[test]
    fn rules_of_the_cldr() {
        let numbers = (0..2_200u128).chain((0..18).flat_map(|e| {
            let power = 10u128.pow(e);
            [power, power + 1, 2 * power, 3 * power + 11, 9 * power + 80, 999 * power / 10]
        }));
        for n in numbers.filter(|n| *n < 1_000_000_000_000_000_000) {
            let digits = n.to_string();
            for (ordinal, set) in [(false, "%spellout-cardinal-verbose"), (true, "%spellout-ordinal-verbose")] {
                let own = styled(&digits, "w", "en", ordinal, None);
                assert_eq!(styled(&digits, "w", "en", ordinal, Some(set)).replace(',', ""), own);
                for tag in ["da", "de", "es", "fr", "it", "nl", "nn", "no", "pl", "pt", "pt-PT", "sv"] {
                    for variant in [None, Some("-a"), Some("-e"), Some("-er"), Some("-s")] {
                        let words = styled(&digits, "w", tag, ordinal, variant);
                        assert!(words.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '-'), "{tag} {n}: {words}");
                    }
                }
            }
        }
    }

    #[test]
    fn digit_patterns() {
        assert_eq!(fmt("1500000", "#,##0"), "1,500,000");
        assert_eq!(fmt("123456789", "0,0,00,0"), "12345,6,78,9");
        assert_eq!(fmt("123456789", "00,00,00"), "1,23,45,67,89");
        assert_eq!(fmt("123456789", "000,00,00"), "12345,67,89");
        assert_eq!(fmt("602347826", "#(000)000-000"), "602)347-826");
        assert_eq!(fmt("12345678901", "# 000"), "12 345 678 901");
        assert_eq!(fmt("5", "001"), "005");
        assert!(digit_pattern("0#").is_err());
        assert!(digit_pattern("0,000,").is_err());
        assert!(digit_pattern(",123").is_err());
        assert!(digit_pattern("0,,0").is_err());
        assert!(digit_pattern("1\u{661}").is_err());
        assert_eq!(fmt("12", "\u{661}"), "\u{661}\u{662}");
    }

    #[test]
    fn sequences() {
        assert_eq!(fmt("28", "a"), "ab");
        assert_eq!(fmt("1999", "I"), "MCMXCIX");
        assert_eq!(fmt("123", "w"), "one hundred and twenty-three");
        assert_eq!(fmt("0", "Ww"), "Zero");
        assert_eq!(styled("100", "w", "en", true, None), "one hundredth");
        assert_eq!(styled("21", "Ww", "en", true, None), "Twenty-First");
        assert_eq!(styled("12", "1", "en", true, None), "12th");
        assert_eq!(styled("22", "1", "en", true, None), "22nd");
        assert_eq!(fmt("3", "\u{2460}"), "\u{2462}");
    }

    #[test]
    fn ideographs() {
        for (n, expected) in [
            ("0", "〇"),
            ("1", "一"),
            ("10", "十"),
            ("11", "十一"),
            ("302", "三百二"),
            ("1111", "千百十一"),
            ("2025", "二千二十五"),
            ("10000", "一万"),
            ("12345", "一万二千三百四十五"),
            ("10000000", "千万"),
            ("100000001", "一億一"),
            (
                "999999999999999999999999",
                "九千九百九十九垓九千九百九十九京九千九百九十九兆九千九百九十九億九千九百九十九万九千九百九十九",
            ),
            ("1000000000000000000000000", "1000000000000000000000000"),
        ] {
            assert_eq!(fmt(n, "一"), expected);
        }
        // Only the character for one is a token.
        assert_eq!(fmt("2", "二"), "2");
    }

    #[test]
    fn modifiers() {
        assert_eq!(format_modifier("o").unwrap(), (true, None));
        assert_eq!(format_modifier("o(-er)").unwrap(), (true, Some("-er")));
        assert_eq!(format_modifier("c(-e)t").unwrap(), (false, Some("-e")));
        assert!(!format_modifier("c").unwrap().0);
        assert!(!format_modifier("t").unwrap().0);
        assert!(format_modifier("o(-er)z").is_err());
        assert!(format_modifier("o(").is_err());
        assert!(format_modifier("o()").is_err());
    }
}
