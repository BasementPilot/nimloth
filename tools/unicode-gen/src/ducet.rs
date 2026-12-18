//! Generates `crates/nimloth-functions/src/unicode/ducet.rs` from the Default
//! Unicode Collation Element Table (`allkeys.txt` of UTS #10).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

/// `(variable, primary, secondary, tertiary)`
type Element = (bool, u32, u32, u32);

fn hex(s: &str) -> Result<u32, String> {
    u32::from_str_radix(s.trim(), 16).map_err(|_| format!("bad hexadecimal number {s:?}"))
}

fn elements(text: &str) -> Result<Vec<Element>, String> {
    let mut out = Vec::new();
    for part in text.trim().split('[').skip(1) {
        let part = part.trim().strip_suffix(']').ok_or_else(|| format!("bad collation element {part:?}"))?;
        let variable = part.starts_with('*');
        let weights: Vec<u32> = part[1..].split('.').map(hex).collect::<Result<_, _>>()?;
        let [primary, secondary, tertiary] = weights[..] else { return Err(format!("bad collation element {part:?}")) };
        if primary > 0xFFFF || secondary > 0x1FF || tertiary > 0x1F {
            return Err(format!("a weight is too large: {part:?}"));
        }
        out.push((variable, primary, secondary, tertiary));
    }
    Ok(out)
}

/// Consecutive characters whose elements are the same, or a single element
/// with primary weights that increase by one.
struct Run {
    first: u32,
    last: u32,
    elements: Vec<u32>,
    step: Option<u32>,
}

/// The element lists of all runs and contractions, each stored once.
#[derive(Default)]
struct Pool {
    data: Vec<u32>,
    offsets: HashMap<Vec<u32>, usize>,
}

impl Pool {
    fn add(&mut self, list: &[u32]) -> usize {
        if let Some(offset) = self.offsets.get(list) {
            return *offset;
        }
        let offset = self.data.len();
        self.data.extend(list);
        self.offsets.insert(list.to_vec(), offset);
        offset
    }
}

/// Writes `items` with several on a line.
fn rows(o: &mut String, items: &[String]) {
    let mut line = String::new();
    for item in items {
        if line.len() + item.len() > 110 {
            let _ = writeln!(o, "   {line}");
            line.clear();
        }
        let _ = write!(line, " {item},");
    }
    if !line.is_empty() {
        let _ = writeln!(o, "   {line}");
    }
    let _ = writeln!(o, "];\n");
}

/// The Rust source of the tables.
pub fn generate(text: &str) -> Result<String, String> {
    let mut version = "";
    let mut implicit: Vec<(u32, u32, u32)> = Vec::new();
    let mut single: BTreeMap<u32, Vec<Element>> = BTreeMap::new();
    let mut contractions: BTreeMap<Vec<u32>, Vec<Element>> = BTreeMap::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(v) = line.strip_prefix("@version ") {
            version = v.trim();
        } else if let Some(range) = line.strip_prefix("@implicitweights ") {
            let (range, base) = range.split_once(';').ok_or("bad @implicitweights")?;
            let (first, last) = range.split_once("..").ok_or("bad @implicitweights")?;
            implicit.push((hex(first)?, hex(last)?, hex(base)?));
        } else if let Some((characters, list)) = line.split_once(';') {
            let characters: Vec<u32> = characters.split_whitespace().map(hex).collect::<Result<_, _>>()?;
            let list = elements(list)?;
            match characters[..] {
                [c] => drop(single.insert(c, list)),
                [_, _] | [_, _, _] => drop(contractions.insert(characters, list)),
                _ => return Err(format!("unexpected number of characters: {line}")),
            }
        }
    }
    if version.is_empty() || single.is_empty() {
        return Err("this is not allkeys.txt".into());
    }

    // The variable elements are those up to a primary weight, so the table
    // need not mark them.
    let all = || single.values().chain(contractions.values()).flatten();
    let last_variable = all().filter(|e| e.0).map(|e| e.1).max().unwrap_or(0);
    let first_variable = all().filter(|e| e.0).map(|e| e.1).min().unwrap_or(0);
    if all().any(|e| e.0 != (first_variable..=last_variable).contains(&e.1)) {
        return Err("variable elements are not contiguous".into());
    }
    // The ends of the groups of maxVariable (F&O §5.3.4), found by the first
    // characters of the next: the groups follow each other.
    let primary = |c: char| -> Result<u32, String> {
        single.get(&u32::from(c)).and_then(|l| l.first()).map(|e| e.1).ok_or_else(|| format!("{c:?} is missing"))
    };
    let (punctuation, symbol, currency) = (primary('\u{203E}')?, primary('`')?, primary('¤')?);
    let digit = primary('0')?;
    if !(first_variable < punctuation && punctuation < symbol && symbol < currency && currency < digit) {
        return Err("the groups of characters are not in the expected order".into());
    }

    let pack = |list: &[Element]| -> Vec<u32> { list.iter().map(|(_, p, s, t)| p << 14 | s << 5 | t).collect() };
    let mut runs: Vec<Run> = Vec::new();
    for (c, list) in &single {
        let list = pack(list);
        if let Some(run) = runs.last_mut().filter(|r| r.last + 1 == *c) {
            let n = c - run.first;
            let step = match (&run.elements[..], &list[..]) {
                (a, b) if a == b => Some(0),
                ([a], [b]) if *b == a + (n << 14) => Some(1),
                _ => None,
            };
            if step.is_some() && run.step.is_none_or(|s| Some(s) == step) {
                run.last = *c;
                run.step = step;
                continue;
            }
        }
        runs.push(Run { first: *c, last: *c, elements: list, step: None });
    }

    let mut pool = Pool::default();
    let runs: Vec<String> = runs
        .iter()
        .map(|r| {
            let offset = pool.add(&r.elements);
            let step = r.step.unwrap_or(0);
            format!("(0x{:X}, 0x{:X}, {offset}, {}, {step})", r.first, r.last, r.elements.len())
        })
        .collect();
    let contractions: Vec<String> = contractions
        .iter()
        .map(|(characters, list)| {
            let list = pack(list);
            let third = characters.get(2).copied().unwrap_or(0);
            let offset = pool.add(&list);
            format!("([0x{:X}, 0x{:X}, 0x{third:X}], {offset}, {})", characters[0], characters[1], list.len())
        })
        .collect();
    if pool.data.len() > usize::from(u16::MAX) {
        return Err("too many collation elements".into());
    }

    let mut o = String::new();
    let _ = writeln!(o, "//! The Default Unicode Collation Element Table, version {version}. GENERATED by");
    let _ = writeln!(o, "//! tools/unicode-gen — do not edit.");
    let _ = writeln!(o, "//!");
    let _ = writeln!(o, "//! Regenerate with `cargo run -p nimloth-unicode-gen -- --ducet <allkeys.txt> <this file>`.");
    let _ = writeln!(o, "//!");
    let _ = writeln!(o, "//! Derived from allkeys.txt, Copyright Unicode, Inc. Terms of use and license:");
    let _ = writeln!(o, "//! <https://www.unicode.org/copyright.html>.");
    let _ = writeln!(o);
    let _ = writeln!(o, "/// The version of the table.");
    let _ = writeln!(o, "pub const VERSION: &str = \"{version}\";\n");
    for (name, value, what) in [
        ("FIRST_VARIABLE", first_variable, "The first primary weight of variable elements (white space)."),
        ("PUNCTUATION", punctuation, "The first primary weight of punctuation."),
        ("SYMBOL", symbol, "The first primary weight of symbols."),
        ("LAST_SYMBOL", last_variable, "The last primary weight of symbols. Modifier letters follow."),
        ("CURRENCY", currency, "The first primary weight of currency symbols."),
        ("DIGIT", digit, "The primary weight of the digit zero, which those of 1 to 9 follow."),
    ] {
        let _ = writeln!(o, "/// {what}");
        let _ = writeln!(o, "pub const {name}: u16 = 0x{value:X};");
    }
    let _ = writeln!(o);
    let _ = writeln!(o, "/// `(first, last, base)` of the blocks with implicit weights besides Han.");
    let _ = writeln!(o, "pub static IMPLICIT: &[(u32, u32, u16)] = &[");
    rows(&mut o, &implicit.iter().map(|(a, b, w)| format!("(0x{a:X}, 0x{b:X}, 0x{w:X})")).collect::<Vec<_>>());
    let _ = writeln!(o, "/// `(first, last, offset into ELEMENTS, length, step)`: what the primary weight");
    let _ = writeln!(o, "/// increases by from character to character.");
    let _ = writeln!(o, "pub static CHARACTERS: &[(u32, u32, u16, u8, u8)] = &[");
    rows(&mut o, &runs);
    let _ = writeln!(o, "/// `(characters, offset into ELEMENTS, length)`, with 0 for a missing third one.");
    let _ = writeln!(o, "pub static CONTRACTIONS: &[([u32; 3], u16, u8)] = &[");
    rows(&mut o, &contractions);
    let _ = writeln!(o, "/// Elements: the primary weight in the upper 18 bits, 9 bits for the secondary");
    let _ = writeln!(o, "/// and 5 bits for the tertiary weight.");
    let _ = writeln!(o, "pub static ELEMENTS: &[u32] = &[");
    rows(&mut o, &pool.data.iter().map(|e| format!("0x{e:X}")).collect::<Vec<_>>());
    while o.ends_with("\n\n") {
        o.pop();
    }
    Ok(o)
}
