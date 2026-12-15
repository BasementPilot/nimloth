//! The Unicode Collation Algorithm (UTS #10) with the Default Unicode
//! Collation Element Table: from a string to its collation elements.

use crate::unicode::{self, ducet};

/// What happens to variable elements (UTS #10 §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alternate {
    NonIgnorable,
    Shifted,
    Blanked,
}

/// A collation element and the bytes of the input it comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Element {
    pub primary: u16,
    pub secondary: u16,
    pub tertiary: u8,
    /// The fourth weight, which shifting sets.
    pub quaternary: u16,
    /// Whether the element belongs to the one before it: both were derived
    /// from the same character or number.
    pub continued: bool,
    pub start: usize,
    pub end: usize,
}

impl Element {
    /// Whether the element stands for an uppercase character: those have
    /// certain tertiary weights (UTS #10 §8.3, Tertiary Weight Table).
    pub fn is_upper(&self) -> bool {
        matches!(self.tertiary, 0x08..=0x0C | 0x0E | 0x11 | 0x12 | 0x1D)
    }
}

/// A character of the decomposed string.
struct Char {
    c: char,
    class: u8,
    start: usize,
    end: usize,
    /// Whether it was already used for a discontiguous contraction.
    used: bool,
    /// For non-starters: the end of the run of them.
    run_end: usize,
}

/// Step 1: the canonical decomposition, with the input of every character.
fn decompose(s: &str) -> Vec<Char> {
    let mut out: Vec<Char> = Vec::with_capacity(s.len());
    let mut buffer = Vec::new();
    for (start, c) in s.char_indices() {
        let end = start + c.len_utf8();
        if c.is_ascii() {
            out.push(Char { c, class: 0, start, end, used: false, run_end: 0 });
            continue;
        }
        unicode::decompose_into(c, false, &mut buffer);
        out.extend(buffer.drain(..).map(|c| Char {
            c,
            class: unicode::combining_class(c),
            start,
            end,
            used: false,
            run_end: 0,
        }));
    }
    let mut i = 0;
    while i < out.len() {
        let n = out[i..].iter().take_while(|c| c.class != 0).count();
        out[i..i + n].sort_by_key(|c| c.class);
        out[i..i + n].iter_mut().for_each(|c| c.run_end = i + n);
        i += n + 1;
    }
    out
}

/// The unified ideographs outside of the basic block.
const EXTENSIONS: [(u32, u32); 10] = [
    (0x3400, 0x4DBF),
    (0x20000, 0x2A6DF),
    (0x2A700, 0x2B73F),
    (0x2B740, 0x2B81F),
    (0x2B820, 0x2CEAF),
    (0x2CEB0, 0x2EBEF),
    (0x2EBF0, 0x2EE5F),
    (0x30000, 0x3134F),
    (0x31350, 0x323AF),
    (0x323B0, 0x3347F),
];

/// The two primary weights of a character that the table does not have
/// (UTS #10 §10.1.3).
fn implicit_weights(c: char) -> (u16, u16) {
    let cp = u32::from(c);
    let within = |(first, last): (u32, u32)| (first..=last).contains(&cp);
    if let Some((_, _, base)) = ducet::IMPLICIT.iter().find(|(first, last, _)| within((*first, *last))) {
        let first = ducet::IMPLICIT.iter().filter(|r| r.2 == *base).map(|r| r.0).min().unwrap_or(0);
        return (*base, (cp - first) as u16 | 0x8000);
    }
    // The twelve unified ideographs among the compatibility ideographs.
    let compatibility = matches!(
        cp,
        0xFA0E | 0xFA0F | 0xFA11 | 0xFA13 | 0xFA14 | 0xFA1F | 0xFA21 | 0xFA23 | 0xFA24 | 0xFA27 | 0xFA28 | 0xFA29
    );
    let base = if within((0x4E00, 0x9FFF)) || compatibility {
        0xFB40
    } else if EXTENSIONS.iter().any(|r| within(*r)) {
        0xFB80
    } else {
        0xFBC0
    };
    (base + (cp >> 15) as u16, (cp & 0x7FFF) as u16 | 0x8000)
}

/// A list of elements in the table, and what to add to the primary weight.
type Entry = (&'static [u32], u32);

fn list(offset: u16, length: u8) -> &'static [u32] {
    let offset = usize::from(offset);
    ducet::ELEMENTS.get(offset..offset + usize::from(length)).unwrap_or_default()
}

fn character(c: char) -> Option<Entry> {
    let cp = u32::from(c);
    let i = ducet::CHARACTERS.partition_point(|r| r.0 <= cp).checked_sub(1)?;
    let (first, last, offset, length, step) = *ducet::CHARACTERS.get(i)?;
    (cp <= last).then(|| (list(offset, length), (cp - first) * u32::from(step)))
}

fn contraction(characters: [u32; 3]) -> Option<Entry> {
    let i = ducet::CONTRACTIONS.binary_search_by_key(&characters, |r| r.0).ok()?;
    ducet::CONTRACTIONS.get(i).map(|(_, offset, length)| (list(*offset, *length), 0))
}

fn starts_contraction(c: char) -> bool {
    let cp = u32::from(c);
    let i = ducet::CONTRACTIONS.partition_point(|r| r.0[0] < cp);
    ducet::CONTRACTIONS.get(i).is_some_and(|r| r.0[0] == cp)
}

/// The longest entry of the table that starts at `chars[i]` (step 2.1).
/// Returns the index after its contiguous part and the end of its input.
fn longest_match(chars: &mut [Char], i: usize) -> (Option<Entry>, usize, usize) {
    let mut next = i + 1;
    let mut end = chars[i].end;
    let mut entry = character(chars[i].c);
    if !starts_contraction(chars[i].c) {
        return (entry, next, end);
    }
    let mut key = [u32::from(chars[i].c), 0, 0];
    let mut length = 1;
    // Every beginning of an entry is an entry, too.
    while length < 3 {
        let Some(c) = chars.get(next).filter(|c| !c.used) else { break };
        key[length] = u32::from(c.c);
        let Some(found) = contraction(key) else {
            key[length] = 0;
            break;
        };
        (entry, length, next, end) = (Some(found), length + 1, next + 1, end.max(c.end));
    }
    // Non-starters that are not blocked: there is none of the same or a
    // higher class, and no starter, before them. The run is sorted by class,
    // and what was used before is at the start of its class, so only the
    // first unused character of each class matters.
    let run_end = chars.get(next).map_or(next, |c| c.run_end);
    let mut at = next;
    while length < 3 && at < run_end {
        let class = chars[at].class;
        let first = at + chars[at..run_end].partition_point(|c| c.class == class && c.used);
        if first == run_end || chars[first].class != class {
            at = first;
            continue;
        }
        key[length] = u32::from(chars[first].c);
        if let Some(found) = contraction(key) {
            (entry, length, end) = (Some(found), length + 1, end.max(chars[first].end));
            chars[first].used = true;
            at = first + 1;
        } else {
            key[length] = 0;
            at = first + chars[first..run_end].partition_point(|c| c.class <= class);
        }
    }
    (entry, next, end)
}

/// The collation elements of `s`. With `numeric`, the elements of a decimal
/// number order it by its value, between symbols and other numbers.
pub(crate) fn elements(s: &str, numeric: bool) -> Vec<Element> {
    let mut chars = decompose(s);
    let mut out: Vec<Element> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i].used {
            i += 1;
            continue;
        }
        if numeric && unicode::is_decimal_digit(chars[i].c) {
            i = number(&chars, i, &mut out);
            continue;
        }
        let start = chars[i].start;
        let c = chars[i].c;
        let (entry, next, end) = longest_match(&mut chars, i);
        i = next;
        let element = |primary: u16, secondary: u16, tertiary: u8, continued: bool| Element {
            primary,
            secondary,
            tertiary,
            quaternary: 0,
            continued,
            start,
            end,
        };
        match entry {
            Some((list, add)) => out.extend(
                list.iter()
                    .map(|e| element(((e >> 14) + add) as u16, (e >> 5 & 0x1FF) as u16, (e & 0x1F) as u8, false)),
            ),
            None => {
                let (first, second) = implicit_weights(c);
                out.push(element(first, 0x20, 2, false));
                out.push(element(second, 0, 0, true));
            }
        }
    }
    out
}

/// The elements of the number at `i`: its magnitude and then its digits
/// without leading zeros. Returns the index after it.
fn number(chars: &[Char], i: usize, out: &mut Vec<Element>) -> usize {
    let digit = |c: char| {
        let primary = character(c).and_then(|(list, add)| list.first().map(|e| (e >> 14) + add));
        primary.map_or(0, |p| p.saturating_sub(u32::from(ducet::DIGIT)).min(9) as u16)
    };
    let length = chars[i..].iter().take_while(|c| unicode::is_decimal_digit(c.c)).count();
    let (start, end) = (chars[i].start, chars[i + length - 1].end);
    let digits: Vec<u16> = chars[i..i + length].iter().map(|c| digit(c.c)).skip_while(|d| *d == 0).collect();
    let mut add = |primary: u16, continued: bool| {
        let (secondary, tertiary) = if continued { (0, 0) } else { (0x20, 2) };
        out.push(Element { primary, secondary, tertiary, quaternary: 0, continued, start, end });
    };
    add(ducet::DIGIT, false);
    let size = digits.len().min(u32::MAX as usize) as u32;
    // A weight must not be 0. 15 bits each leave room for that.
    for shift in [30, 15, 0] {
        add((size >> shift & 0x7FFF) as u16 + 1, true);
    }
    for group in digits.chunks(4) {
        add(group.iter().fold(0, |n, d| n * 10 + d) + 1, true);
    }
    i + length
}

/// Applies the treatment of variable elements, which are those with
/// primary weights up to `last` (UTS #10 §4).
pub(crate) fn alternate(elements: &mut [Element], alternate: Alternate, last: u16) {
    let mut after_variable = false;
    for e in elements {
        if alternate == Alternate::NonIgnorable {
            e.quaternary = if e.primary == 0 && e.secondary == 0 && e.tertiary == 0 { 0 } else { 0xFFFF };
            continue;
        }
        let letter = (ducet::LAST_SYMBOL + 1..ducet::CURRENCY).contains(&e.primary);
        let variable = !e.continued && !letter && (ducet::FIRST_VARIABLE..=last).contains(&e.primary);
        let ignorable = e.primary == 0;
        if variable || (ignorable && after_variable) {
            e.quaternary = if variable && alternate == Alternate::Shifted { e.primary } else { 0 };
            (e.primary, e.secondary, e.tertiary) = (0, 0, 0);
        } else {
            let nothing = ignorable && e.secondary == 0 && e.tertiary == 0;
            e.quaternary = if nothing { 0 } else { 0xFFFF };
        }
        after_variable = variable || (ignorable && after_variable);
    }
}
