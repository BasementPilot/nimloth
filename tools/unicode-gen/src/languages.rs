//! Generates `crates/pegnix-functions/src/languages/table.rs` from the Unicode
//! Common Locale Data Repository (the directory `common` of a release of
//! CLDR): names of months, days, halves of the day and eras (`main/*.xml`),
//! and the rules for number words and ordinals (`rbnf/*.xml`, UTS #35 Part 3).

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use pegnix_xdm::{Node, NodeKind};
use pegnix_xml::{ParseOptions, parse_document};

/// The languages of the table. `root.xml` supplies what they lack.
const LANGUAGES: [&str; 5] = ["de", "en", "es", "fr", "it"];
const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

fn read(dir: &Path, kind: &str, language: &str) -> Result<Node, String> {
    let path = dir.join(kind).join(format!("{language}.xml"));
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let document = parse_document(&bytes, &ParseOptions::default()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(document.root())
}

fn elements(node: &Node) -> impl Iterator<Item = Node> {
    node.children().filter(|c| c.kind() == NodeKind::Element)
}

fn attribute(node: &Node, name: &str) -> Option<String> {
    node.attribute(None, name).map(|a| a.string_value())
}

/// Follows a path of steps such as `monthContext:format` (an element and
/// its `type`).
fn find(node: &Node, path: &[&str]) -> Option<Node> {
    let Some((step, rest)) = path.split_first() else { return Some(node.clone()) };
    let (name, ty) = step.split_once(':').map_or((*step, None), |(n, t)| (n, Some(t)));
    elements(node)
        .filter(|c| c.name().is_some_and(|n| n.local_name() == name) && attribute(c, "alt").is_none())
        .filter(|c| ty.is_none() || attribute(c, "type").as_deref() == ty)
        .find_map(|c| find(&c, rest))
}

const CALENDAR: [&str; 4] = ["ldml", "dates", "calendars", "calendar:gregorian"];

fn calendar(root: &Node, path: &[&str]) -> Option<String> {
    let path: Vec<&str> = CALENDAR.iter().chain(path).copied().collect();
    find(root, &path).map(|n| n.string_value())
}

/// A name and its abbreviations, without the points that mark them.
fn names(root: &Node, group: &str, context: &str, width: &str, item: &str, key: &str) -> Result<String, String> {
    let item = format!("{item}:{key}");
    let get =
        |ctx: &str, w: &str| calendar(root, &[group, &format!("{context}:{ctx}"), &format!("{width}:{w}"), &item]);
    let wide = get("format", "wide").ok_or_else(|| format!("no name of {item}"))?;
    let short: BTreeSet<String> =
        [("stand-alone", "abbreviated"), ("format", "abbreviated"), ("stand-alone", "short"), ("format", "short")]
            .iter()
            .filter_map(|(c, w)| get(c, w))
            .map(|s| s.trim_end_matches('.').to_lowercase())
            .filter(|s| s.chars().count() < wide.chars().count())
            .collect();
    let mut short: Vec<String> = short.into_iter().collect();
    // The longest first.
    short.sort_by_key(|s| std::cmp::Reverse(s.chars().count()));
    Ok(format!("Name {{ wide: {wide:?}, short: &{short:?} }}"))
}

/// The divisor of a rule: the greatest power of the radix (10, if none is
/// given) that is not greater than the base value.
fn divisor(base: u64, radix: u64) -> Result<u64, String> {
    if radix < 2 {
        return Err(format!("bad radix {radix}"));
    }
    let mut divisor = 1;
    while base / divisor >= radix {
        divisor *= radix;
    }
    Ok(divisor)
}

struct RuleSet {
    name: String,
    rules: Vec<(u64, u64, String)>,
}

fn rule_sets(text: &str) -> Result<Vec<RuleSet>, String> {
    let mut sets: Vec<RuleSet> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with('%') {
            let name = line.strip_suffix(':').ok_or_else(|| format!("bad name of a rule set {line:?}"))?;
            sets.push(RuleSet { name: name.to_owned(), rules: Vec::new() });
            continue;
        }
        let bad = || format!("bad rule {line:?}");
        let (key, body) = line.split_once(':').ok_or_else(bad)?;
        let set = sets.last_mut().ok_or_else(bad)?;
        // Rules for negative numbers, fractions, infinity and NaN.
        if matches!(key, "-x" | "x.x" | "x,x" | "Inf" | "NaN") {
            continue;
        }
        let (base, radix) = key.split_once('/').unwrap_or((key, "10"));
        let base: u64 = base.parse().map_err(|_| bad())?;
        let divisor = divisor(base, radix.parse().map_err(|_| bad())?)?;
        let body = body.trim_start().strip_suffix(';').ok_or_else(bad)?;
        // An apostrophe protects a space at the start. Soft hyphens only
        // tell where words could be divided.
        let body = body.strip_prefix('\'').unwrap_or(body).replace('\u{ad}', "");
        if set.rules.last().is_some_and(|(previous, ..)| *previous >= base) {
            return Err(format!("{line:?} is out of order"));
        }
        set.rules.push((base, divisor, body));
    }
    Ok(sets)
}

/// Checks that a rule has only the syntax that Pegnix implements, and
/// returns the names of the sets it uses.
fn references(body: &str) -> Result<Vec<String>, String> {
    let bad = || format!("rule with unknown syntax {body:?}");
    let mut names = Vec::new();
    let mut rest = body;
    let mut bracket = false;
    while let Some(i) = rest.find(['<', '>', '=', '[', ']', '$', '#']) {
        let c = rest[i..].chars().next().ok_or_else(bad)?;
        let after = &rest[i + 1..];
        rest = match c {
            '[' | ']' => {
                if bracket == (c == '[') {
                    return Err(bad());
                }
                bracket = c == '[';
                after
            }
            '$' => {
                let (plural, after) = after.split_once(")$").ok_or_else(bad)?;
                if !(plural.starts_with("(cardinal,") || plural.starts_with("(ordinal,")) || !plural.contains("other{")
                {
                    return Err(bad());
                }
                after
            }
            '#' => return Err(bad()),
            _ => {
                let (name, after) = after.split_once(c).ok_or_else(bad)?;
                match name {
                    "" if c != '=' => {}
                    "#,##0" if c == '=' => {}
                    _ if name.starts_with('%') => names.push(name.to_owned()),
                    _ => return Err(bad()),
                }
                if after.starts_with(c) {
                    return Err(bad());
                }
                after
            }
        };
    }
    if bracket { Err(bad()) } else { Ok(names) }
}

fn language(out: &mut String, dir: &Path, code: &str, root: &(Node, Vec<RuleSet>)) -> Result<(), String> {
    let main = read(dir, "main", code)?;
    let _ = writeln!(out, "    Language {{\n        code: {code:?},\n        months: [");
    for month in 1..=12 {
        let name = names(&main, "months", "monthContext", "monthWidth", "month", &month.to_string())?;
        let _ = writeln!(out, "            {name},");
    }
    out.push_str("        ],\n        days: [\n");
    for day in DAYS {
        let name = names(&main, "days", "dayContext", "dayWidth", "day", day)?;
        let _ = writeln!(out, "            {name},");
    }
    out.push_str("        ],\n");
    let period = |key: &str| {
        let path = ["dayPeriods", "dayPeriodContext:format", "dayPeriodWidth:abbreviated", key];
        calendar(&main, &path).or_else(|| calendar(&root.0, &path)).ok_or(format!("no {key}"))
    };
    let _ = writeln!(out, "        halves: [{:?}, {:?}],", period("dayPeriod:am")?, period("dayPeriod:pm")?);
    let era = |key: &str| {
        let path = ["eras", "eraAbbr", key];
        calendar(&main, &path).or_else(|| calendar(&root.0, &path)).ok_or(format!("no {key}"))
    };
    let _ = writeln!(out, "        eras: [{:?}, {:?}],", era("era:0")?, era("era:1")?);
    let mut sets = rule_sets(&read(dir, "rbnf", code)?.string_value())?;
    if !sets.iter().any(|s| s.name == "%digits-ordinal") {
        let inherited = root.1.iter().find(|s| s.name == "%digits-ordinal").ok_or("no digits-ordinal")?;
        sets.push(RuleSet { name: inherited.name.clone(), rules: inherited.rules.clone() });
    }
    out.push_str("        rule_sets: &[\n");
    for set in &sets {
        if set.rules.first().is_none_or(|r| r.0 > 1) {
            return Err(format!("{} has no rule for 1", set.name));
        }
        let _ =
            writeln!(out, "            RuleSet {{\n                name: {:?},\n                rules: &[", set.name);
        for (base, divisor, body) in &set.rules {
            for name in references(body)? {
                if !sets.iter().any(|s| s.name == name) {
                    return Err(format!("{code}: there is no rule set {name}"));
                }
            }
            let _ = writeln!(out, "                    Rule({base}, {divisor}, {body:?}),");
        }
        out.push_str("                ],\n            },\n");
    }
    out.push_str("        ],\n    },\n");
    Ok(())
}

pub fn generate(dir: &Path) -> Result<String, String> {
    let root = (read(dir, "main", "root")?, rule_sets(&read(dir, "rbnf", "root")?.string_value())?);
    let mut out = String::from(
        "//! Names and number words of languages, from the Unicode CLDR 49. GENERATED by\n\
         //! tools/unicode-gen — do not edit.\n//!\n\
         //! Regenerate with `cargo run -p pegnix-unicode-gen -- --languages <CLDR common directory> <this file>`.\n//!\n\
         //! Copyright (c) 1991-2026 Unicode, Inc. Unicode License V3,\n\
         //! see LICENSES/Unicode-3.0.txt and THIRD-PARTY.md.\n\n\
         use super::{Language, Name, Rule, RuleSet};\n\n\
         /// Sorted by code.\n\
         pub static LANGUAGES: &[Language] = &[\n",
    );
    for code in LANGUAGES {
        language(&mut out, dir, code, &root)?;
    }
    out.push_str("];\n");
    Ok(out)
}
