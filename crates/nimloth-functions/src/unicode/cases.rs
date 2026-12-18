//! Case mappings (Unicode §3.13, §5.18) that do not depend on a language.

use super::tables;

/// The character or the characters that `c` becomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Mapped {
    One(char),
    Several(&'static str),
}

impl Mapped {
    pub(crate) fn push_to(self, out: &mut String) {
        match self {
            Self::One(c) => out.push(c),
            Self::Several(text) => out.push_str(text),
        }
    }
}

type Runs = [(u32, u32, u8, i32)];

fn map(c: char, runs: &'static Runs, full: &'static [(char, &'static str)]) -> Mapped {
    let code = u32::from(c);
    let run = runs.partition_point(|(first, ..)| *first <= code).checked_sub(1).and_then(|i| runs.get(i));
    if let Some((first, last, step, distance)) = run {
        if code <= *last && (code - first) % u32::from(*step) == 0 {
            return Mapped::One(code.checked_add_signed(*distance).and_then(char::from_u32).unwrap_or(c));
        }
    }
    match full.binary_search_by_key(&c, |(c, _)| *c) {
        Ok(i) => full.get(i).map_or(Mapped::One(c), |(_, text)| Mapped::Several(text)),
        Err(_) => Mapped::One(c),
    }
}

/// The lower case of a character, whatever is next to it.
pub(crate) fn lower(c: char) -> Mapped {
    if c.is_ascii() {
        return Mapped::One(c.to_ascii_lowercase());
    }
    map(c, tables::LOWERCASE, tables::LOWERCASE_FULL)
}

/// The upper case of a character.
pub(crate) fn upper(c: char) -> Mapped {
    if c.is_ascii() {
        return Mapped::One(c.to_ascii_uppercase());
    }
    map(c, tables::UPPERCASE, tables::UPPERCASE_FULL)
}

/// The characters that have another lower or upper case.
pub(crate) fn changed() -> impl Iterator<Item = char> {
    let runs = tables::LOWERCASE.iter().chain(tables::UPPERCASE);
    let single = runs.flat_map(|(first, last, step, _)| (*first..=*last).step_by(usize::from(*step)));
    let full = tables::LOWERCASE_FULL.iter().chain(tables::UPPERCASE_FULL).map(|(c, _)| *c);
    single.filter_map(char::from_u32).chain(full)
}

/// A text in upper case.
pub(crate) fn upper_case(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_uppercase();
    }
    let mut out = String::with_capacity(text.len());
    text.chars().for_each(|c| upper(c).push_to(&mut out));
    out
}

/// A text in lower case. The end of a word decides between the two small
/// sigmas, for which only a capital one is changed.
pub(crate) fn lower_case(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        match c {
            '\u{3A3}' if is_final(text, i) => out.push('\u{3C2}'),
            c => lower(c).push_to(&mut out),
        }
    }
    out
}

/// A text with its first character in upper case.
pub(crate) fn capitalized(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    if let Some(first) = chars.next() {
        upper(first).push_to(&mut out);
    }
    out.push_str(chars.as_str());
    out
}

/// The condition `Final_Sigma` for the character at the offset `i`: there is a
/// cased letter before it and none after it, apart from what is ignorable.
fn is_final(text: &str, i: usize) -> bool {
    let cased = |mut chars: &mut dyn Iterator<Item = char>| {
        (&mut chars).find(|c| !contains(tables::CASE_IGNORABLE, *c)).is_some_and(|c| contains(tables::CASED, c))
    };
    let (before, rest) = text.split_at(i);
    cased(&mut before.chars().rev()) && !cased(&mut rest.chars().skip(1))
}

fn contains(ranges: &[(u32, u32)], c: char) -> bool {
    let code = u32::from(c);
    let i = ranges.partition_point(|(first, _)| *first <= code);
    i.checked_sub(1).and_then(|i| ranges.get(i)).is_some_and(|(_, last)| code <= *last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unicode::general_category;

    #[test]
    fn mappings() {
        assert_eq!(upper_case("aßﬁŉ ǆé\u{10FFFF}"), "ASSFIʼN ǄÉ\u{10FFFF}");
        assert_eq!(lower_case("AẞİǄÉ𐐀"), "aßi\u{307}ǆé𐐨");
        assert_eq!(upper_case("ΐ ᾳ ა"), "Ι\u{308}\u{301} ΑΙ Ა");
        assert_eq!(lower(char::from(0xB5)), Mapped::One('µ'));
        assert_eq!(upper('µ'), Mapped::One('Μ'));
        assert_eq!(upper('ı'), Mapped::One('I'));
        // Characters between those of a run.
        assert_eq!((lower('ā'), lower('Ā')), (Mapped::One('ā'), Mapped::One('ā')));
        // New in Unicode 17 and 18, so that older compilers do not know them.
        assert_eq!(lower('\u{A7CE}'), Mapped::One('\u{A7CF}'));
        assert_eq!(upper('\u{A7CF}'), Mapped::One('\u{A7CE}'));
    }

    #[test]
    fn sigmas() {
        for (text, expected) in [
            ("ΟΔΥΣΣΕΥΣ", "οδυσσευς"),
            ("Σ", "σ"),
            ("ΑΣ", "ας"),
            ("ΑΣ.", "ας."),
            ("ΑΣ.Α", "ασ.α"),
            ("Α.Σ Α", "α.ς α"),
            ("ΑΣ1", "ας1"),
            ("1Σ", "1σ"),
            ("Α\u{301}Σ\u{301}", "α\u{301}ς\u{301}"),
            ("ΑσΣ", "ασς"),
            ("ας Α", "ας α"),
        ] {
            assert_eq!(lower_case(text), expected, "{text}");
        }
    }

    /// Where the standard library has another mapping, one of the two does not
    /// know the character as a letter with a case.
    #[test]
    fn like_the_standard_library() {
        let mut others = 0;
        for c in (0..=0x10_FFFF).filter_map(char::from_u32) {
            let (mut l, mut u) = (String::new(), String::new());
            lower(c).push_to(&mut l);
            upper(c).push_to(&mut u);
            if l != c.to_lowercase().to_string() || u != c.to_uppercase().to_string() {
                others += 1;
                let unchanged = c.to_lowercase().eq([c]) && c.to_uppercase().eq([c]);
                let known = general_category(c) != "Cn";
                assert!(unchanged || !known, "U+{:04X}", u32::from(c));
            }
        }
        assert!(others < 200, "{others}");
        let text: String = (0..=0x10_FFFF).step_by(7).filter_map(char::from_u32).collect();
        assert_eq!(lower_case(&text).chars().count(), text.to_lowercase().chars().count());
    }
}
