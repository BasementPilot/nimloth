//! The Unicode Collation Algorithm (UTS #10) with the Default Unicode
//! Collation Element Table, which the rules of a language may change: from a
//! string to its collation elements.

use std::ops::{Deref, DerefMut};

use crate::tailoring::Tailoring;
use crate::unicode::{self, ducet};

/// What happens to variable elements (UTS #10 §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alternate {
    NonIgnorable,
    Shifted,
    Blanked,
}

/// A weight that the table has, or that is computed.
pub(crate) const fn weight(root: u16) -> u64 {
    (root as u64) << 32
}

/// The weight of the table that a weight is or follows.
pub(crate) const fn root(weight: u64) -> u16 {
    (weight >> 32) as u16
}

/// The place among the weights that the rules of a language put between that
/// weight and the next, 0 for the weight itself. It is less than 2^20.
pub(crate) const fn place(weight: u64) -> u64 {
    weight & 0xFFFF_FFFF
}

/// The weights of a collation element. 0 means that there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Weights {
    pub primary: u64,
    pub secondary: u64,
    pub tertiary: u64,
    /// The fourth weight, which shifting sets.
    pub quaternary: u64,
    /// The case: 0 for lowercase and others, 1 for mixed case, 2 for uppercase.
    pub case: u8,
    /// Whether the element belongs to the one before it: both were derived
    /// from the same character or number.
    pub continued: bool,
}

/// The weights of an element of the table, whose primary weight `add` is
/// added to.
pub(crate) fn table_weights(element: u32, add: u32) -> Weights {
    let tertiary = element & 0x1F;
    Weights {
        primary: weight(((element >> 14) + add) as u16),
        secondary: weight((element >> 5 & 0x1FF) as u16),
        tertiary: weight(tertiary as u16),
        quaternary: 0,
        // Uppercase characters have certain tertiary weights (UTS #10 §8.3,
        // Tertiary Weight Table).
        case: if matches!(tertiary, 0x08..=0x0C | 0x0E | 0x11 | 0x12 | 0x1D) { 2 } else { 0 },
        continued: false,
    }
}

/// A collation element and the bytes of the input it comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Element {
    pub weights: Weights,
    pub start: usize,
    pub end: usize,
}

impl Deref for Element {
    type Target = Weights;

    fn deref(&self) -> &Weights {
        &self.weights
    }
}

impl DerefMut for Element {
    fn deref_mut(&mut self) -> &mut Weights {
        &mut self.weights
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

/// The unified ideographs outside of the basic block (`Unified_Ideograph` in
/// `PropList.txt` of Unicode 18.0).
const EXTENSIONS: [(u32, u32); 8] = [
    (0x3400, 0x4DBF),
    (0x20000, 0x2A6DF),
    (0x2A700, 0x2B81E),
    (0x2B820, 0x2CEAD),
    (0x2CEB0, 0x2EBE0),
    (0x2EBF0, 0x2EE5D),
    (0x30000, 0x3134A),
    (0x31350, 0x33479),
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

/// What a string is mapped to.
#[derive(Clone, Copy)]
enum Entry<'t> {
    /// Elements of the table, and what to add to the primary weight.
    Table(&'static [u32], u32),
    /// Those that the rules of a language give it.
    Rule(&'t [Weights]),
}

fn list(offset: u16, length: u8) -> &'static [u32] {
    let offset = usize::from(offset);
    ducet::ELEMENTS.get(offset..offset + usize::from(length)).unwrap_or_default()
}

/// The elements of a character, and what to add to the primary weight.
fn character(c: char) -> Option<(&'static [u32], u32)> {
    let cp = u32::from(c);
    let i = ducet::CHARACTERS.partition_point(|r| r.0 <= cp).checked_sub(1)?;
    let (first, last, offset, length, step) = *ducet::CHARACTERS.get(i)?;
    (cp <= last).then(|| (list(offset, length), (cp - first) * u32::from(step)))
}

fn contraction(characters: [u32; 3]) -> Option<&'static [u32]> {
    let i = ducet::CONTRACTIONS.binary_search_by_key(&characters, |r| r.0).ok()?;
    ducet::CONTRACTIONS.get(i).map(|(_, offset, length)| list(*offset, *length))
}

fn starts_contraction(c: char) -> bool {
    let cp = u32::from(c);
    let i = ducet::CONTRACTIONS.partition_point(|r| r.0[0] < cp);
    ducet::CONTRACTIONS.get(i).is_some_and(|r| r.0[0] == cp)
}

/// The table with the rules of a language, if any.
#[derive(Clone, Copy)]
struct Table<'t>(Option<&'t Tailoring>);

impl<'t> Table<'t> {
    /// The entry of `key`, which is at `chars[i]`.
    fn find(self, key: &[char], chars: &[Char], i: usize) -> Option<Entry<'t>> {
        let before = chars[..i].iter().rev().map(|c| c.c);
        if let Some(elements) = self.0.and_then(|t| t.get(key, before)) {
            return Some(Entry::Rule(elements));
        }
        let (list, add) = match *key {
            [c] => character(c)?,
            [c, ..] if self.0.is_some_and(|t| t.suppresses(c)) => return None,
            [a, b] => (contraction([a, b, '\0'].map(u32::from))?, 0),
            [a, b, c] => (contraction([a, b, c].map(u32::from))?, 0),
            _ => return None,
        };
        Some(Entry::Table(list, add))
    }

    /// Whether there may be entries that are longer than `key`. In the table,
    /// every beginning of an entry is an entry, too.
    fn extends(self, key: &[char]) -> bool {
        self.0.is_some_and(|t| t.is_start(key))
    }
}

/// The longest entry that starts at `chars[i]` (step 2.1). Returns the index
/// after its contiguous part and the end of its input.
fn longest_match<'t>(table: Table<'t>, chars: &mut [Char], i: usize) -> (Option<Entry<'t>>, usize, usize) {
    let c = chars[i].c;
    let mut next = i + 1;
    let mut end = chars[i].end;
    let mut entry = table.find(&[c], chars, i);
    if !starts_contraction(c) && !table.extends(&[c]) {
        return (entry, next, end);
    }
    let mut key = vec![c];
    let mut length = 1;
    let mut last = end;
    for at in next.. {
        let Some(following) = chars.get(at).filter(|c| !c.used) else { break };
        key.push(following.c);
        last = last.max(following.end);
        if let Some(found) = table.find(&key, chars, i) {
            (entry, length, next, end) = (Some(found), key.len(), at + 1, last);
        } else if !table.extends(&key) {
            break;
        }
    }
    key.truncate(length);
    // Non-starters that are not blocked: there is none of the same or a
    // higher class, and no starter, before them. The run is sorted by class,
    // and what was used before is at the start of its class, so only the
    // first unused character of each class matters.
    let run_end = chars.get(next).map_or(next, |c| c.run_end);
    let mut at = next;
    while at < run_end {
        let class = chars[at].class;
        let first = at + chars[at..run_end].partition_point(|c| c.class == class && c.used);
        if first == run_end || chars[first].class != class {
            at = first;
            continue;
        }
        key.push(chars[first].c);
        if let Some(found) = table.find(&key, chars, i) {
            (entry, end) = (Some(found), end.max(chars[first].end));
            chars[first].used = true;
            at = first + 1;
        } else {
            key.pop();
            at = first + chars[first..run_end].partition_point(|c| c.class <= class);
        }
    }
    (entry, next, end)
}

/// The collation elements of `s`. With `numeric`, the elements of a decimal
/// number order it by its value, between symbols and other numbers.
pub(crate) fn elements(s: &str, numeric: bool, tailoring: Option<&Tailoring>) -> Vec<Element> {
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
        let (entry, next, end) = longest_match(Table(tailoring), &mut chars, i);
        i = next;
        let element = |weights: Weights| Element { weights, start, end };
        match entry {
            Some(Entry::Table(list, add)) => out.extend(list.iter().map(|e| element(table_weights(*e, add)))),
            // Also what is ignored has an element, for its place.
            Some(Entry::Rule([])) => out.push(element(Weights::default())),
            Some(Entry::Rule(list)) => out.extend(list.iter().map(|w| element(*w))),
            None => {
                let (first, second) = implicit_weights(c);
                out.push(element(Weights { primary: weight(first), ..common() }));
                out.push(element(Weights { primary: weight(second), continued: true, ..Weights::default() }));
            }
        }
    }
    out
}

/// The weights of most characters after the first level.
fn common() -> Weights {
    Weights { secondary: weight(0x20), tertiary: weight(2), ..Weights::default() }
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
        let others = if continued { Weights::default() } else { common() };
        out.push(Element { weights: Weights { primary: weight(primary), continued, ..others }, start, end });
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
    // After all others, and after that what rules put there.
    let last_weight = |w: &Weights| weight(0xFFFF) | place(w.quaternary);
    for e in elements {
        let ignorable = e.primary == 0;
        let nothing = ignorable && e.secondary == 0 && e.tertiary == 0;
        if alternate == Alternate::NonIgnorable {
            e.quaternary = if nothing { 0 } else { last_weight(e) };
            continue;
        }
        let first = root(e.primary);
        let letter = (ducet::LAST_SYMBOL + 1..ducet::CURRENCY).contains(&first);
        let variable = !e.continued && !letter && (ducet::FIRST_VARIABLE..=last).contains(&first);
        if variable || (ignorable && after_variable) {
            e.quaternary = if variable && alternate == Alternate::Shifted { e.primary } else { 0 };
            (e.primary, e.secondary, e.tertiary) = (0, 0, 0);
        } else {
            e.quaternary = if nothing { 0 } else { last_weight(e) };
        }
        after_variable = variable || (ignorable && after_variable);
    }
}
