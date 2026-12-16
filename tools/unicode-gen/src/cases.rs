//! Case mappings from `UnicodeData.txt`, `SpecialCasing.txt` and
//! `DerivedCoreProperties.txt` (Unicode §3.13, §5.18).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::{Characters, fields, hex, range};

/// Adds the tables to the generated file `o`.
pub(super) fn generate(
    o: &mut String,
    characters: &[Characters<'_>],
    special: &str,
    properties: &str,
) -> Result<(), String> {
    let mut lower = BTreeMap::new();
    let mut upper = BTreeMap::new();
    for c in characters {
        for (mapping, text) in [(&mut upper, c.upper), (&mut lower, c.lower)] {
            if !text.is_empty() {
                mapping.insert(c.first, vec![hex(text)?]);
            }
        }
    }
    // `code; lower; title; upper; (conditions;)`. The only condition that
    // does not depend on a language is that of the final sigma.
    let mut conditions = Vec::new();
    for f in special.lines().filter_map(fields) {
        let [code, to_lower, _, to_upper, rest @ ..] = f.as_slice() else {
            return Err(format!("unexpected fields {f:?}"));
        };
        if let Some(condition) = rest.iter().find(|r| !r.is_empty()) {
            if condition.starts_with(char::is_uppercase) {
                conditions.push(format!("{code} {condition}"));
            }
            continue;
        }
        let code = hex(code)?;
        for (mapping, text) in [(&mut upper, to_upper), (&mut lower, to_lower)] {
            let target = text.split_whitespace().map(hex).collect::<Result<Vec<_>, _>>()?;
            if target == [code] {
                mapping.remove(&code);
            } else {
                mapping.insert(code, target);
            }
        }
    }
    if conditions != ["03A3 Final_Sigma"] {
        return Err(format!("other conditions than expected: {conditions:?}"));
    }
    write(o, "LOWERCASE", "lower", &lower)?;
    write(o, "UPPERCASE", "upper", &upper)?;
    ranges(o, "CASED", "Cased", properties)?;
    ranges(o, "CASE_IGNORABLE", "Case_Ignorable", properties)
}

fn write(o: &mut String, name: &str, case: &str, mapping: &BTreeMap<u32, Vec<u32>>) -> Result<(), String> {
    // Characters with the same distance to their mappings, next to each other
    // or every second one.
    let mut runs: Vec<(u32, u32, u32, i64)> = Vec::new();
    for (code, target) in mapping.iter().filter(|(_, target)| target.len() == 1) {
        let distance = i64::from(target[0]) - i64::from(*code);
        match runs.last_mut() {
            Some((first, last, step, d))
                if *d == distance && (*code - *last == *step || first == last && code - *last == 2) =>
            {
                *step = code - *last;
                *last = *code;
            }
            _ => runs.push((*code, *code, 1, distance)),
        }
    }
    let _ = writeln!(o, "\n/// `(first, last, step, distance)`: the {case} case mappings to one character.");
    let _ = writeln!(o, "pub static {name}: &[(u32, u32, u8, i32)] = &[");
    for (first, last, step, distance) in runs {
        let _ = writeln!(o, "    (0x{first:X}, 0x{last:X}, {step}, {distance}),");
    }
    let _ = writeln!(o, "];\n");
    let _ = writeln!(o, "/// The {case} case mappings to several characters.");
    let _ = writeln!(o, "pub static {name}_FULL: &[(char, &str)] = &[");
    for (code, target) in mapping.iter().filter(|(_, target)| target.len() != 1) {
        let text: String = target.iter().map(|c| format!("\\u{{{c:X}}}")).collect();
        if target.is_empty() {
            return Err(format!("{code:X} has an empty mapping"));
        }
        let _ = writeln!(o, "    ({}, \"{text}\"),", super::ch(*code));
    }
    let _ = writeln!(o, "];");
    Ok(())
}

fn ranges(o: &mut String, name: &str, property: &str, properties: &str) -> Result<(), String> {
    let mut found: Vec<(u32, u32)> = Vec::new();
    for f in properties.lines().filter_map(fields).filter(|f| f.get(1) == Some(&property)) {
        found.push(range(f[0])?);
    }
    if found.is_empty() {
        return Err(format!("no characters with the property {property}"));
    }
    found.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (first, last) in found {
        match merged.last_mut() {
            Some((_, end)) if *end + 1 == first => *end = last,
            _ => merged.push((first, last)),
        }
    }
    let _ = writeln!(o, "\n/// `(first, last)` ranges of the {property} property.");
    let _ = writeln!(o, "pub static {name}: &[(u32, u32)] = &[");
    for (first, last) in merged {
        let _ = writeln!(o, "    (0x{first:X}, 0x{last:X}),");
    }
    let _ = writeln!(o, "];");
    Ok(())
}
