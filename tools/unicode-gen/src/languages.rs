//! Generates `crates/nimloth-functions/src/languages/table.rs` from the Unicode
//! Common Locale Data Repository (the directory `common` of a release of
//! CLDR): names of months, days, halves of the day and eras (`main/*.xml`),
//! and the rules for number words and ordinals (`rbnf/*.xml`, UTS #35 Part 3).

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use nimloth_xdm::{Node, NodeKind};
use nimloth_xml::{ParseOptions, parse_document};

/// The languages of the table with their files, sorted by code. A file
/// supplies what the ones before it lack, and `root.xml` what all lack.
const LANGUAGES: [(&str, &[&str]); 13] = [
    ("da", &["da"]),
    ("de", &["de"]),
    ("en", &["en"]),
    ("es", &["es"]),
    ("fr", &["fr"]),
    ("it", &["it"]),
    ("nl", &["nl"]),
    ("nn", &["nn", "no"]),
    ("no", &["no"]),
    ("pl", &["pl"]),
    ("pt", &["pt"]),
    ("pt-pt", &["pt_PT", "pt"]),
    ("sv", &["sv"]),
];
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

/// The codes of F&O of calendars with months of their own or other eras, and
/// their names in the CLDR.
const CALENDARS: [(&str, &str, usize); 7] = [
    ("AH", "islamic", 12),
    ("AM", "hebrew", 13),
    ("BE", "buddhist", 0),
    ("EE", "ethiopic", 13),
    ("JE", "japanese", 0),
    ("SE", "indian", 12),
    ("SH", "persian", 12),
];

const CALENDAR: [&str; 4] = ["ldml", "dates", "calendars", "calendar:gregorian"];

/// The names of one of those calendars, from the first of `roots` that has them.
fn other_calendar(out: &mut String, roots: &[Node], (code, name, months): (&str, &str, usize)) -> Result<(), String> {
    let step = format!("calendar:{name}");
    let calendars: Vec<Node> = roots.iter().filter_map(|r| find(r, &["ldml", "dates", "calendars", &step])).collect();
    let month = |calendar: &Node, width: &str, number: usize, leap: bool| {
        let width = find(calendar, &["months", "monthContext:format", &format!("monthWidth:{width}")])?;
        let found = elements(&width).find(|m| {
            attribute(m, "type").as_deref() == Some(&number.to_string()) && attribute(m, "yeartype").is_some() == leap
        });
        found.map(|m| m.string_value())
    };
    let _ = write!(out, "            CalendarNames {{\n                code: {code:?},\n                months: &[");
    // The last name for the Hebrew calendar is that of Adar in leap years.
    let keys = (1..=months).map(|n| (n, false)).chain((code == "AM").then_some((7, true)));
    for (number, leap) in keys {
        let (calendar, wide) = calendars
            .iter()
            .find_map(|c| Some((c, month(c, "wide", number, leap)?)))
            .ok_or_else(|| format!("no name of month {number} of {name}"))?;
        let short = month(calendar, "abbreviated", number, leap).map(|s| s.trim_end_matches('.').to_lowercase());
        let short: Vec<String> = short
            .into_iter()
            .filter(|s| s.chars().count() < wide.chars().count() && s.chars().all(char::is_alphabetic))
            .collect();
        let _ = write!(out, "Name {{ wide: {wide:?}, short: &{short:?} }}, ");
    }
    let eras = calendars.iter().find_map(|c| {
        find(c, &["eras", "eraAbbr"]).filter(|e| elements(e).next().is_some_and(|e| attribute(&e, "type").is_some()))
    });
    let eras = eras.ok_or_else(|| format!("no eras of {name}"))?;
    let mut eras: Vec<String> = elements(&eras).map(|e| e.string_value()).collect();
    match code {
        // The era before comes after it, or in front of it.
        "AH" => eras.truncate(1),
        "EE" => drop(eras.remove(0)),
        "JE" => drop(eras.drain(..eras.len().saturating_sub(5))),
        _ => {}
    }
    let _ = writeln!(out, "],\n                eras: &{eras:?},\n            }},");
    Ok(())
}

/// A text of the Gregorian calendar, from the first of `roots` that has it.
fn calendar(roots: &[Node], path: &[&str]) -> Option<String> {
    let path: Vec<&str> = CALENDAR.iter().chain(path).copied().collect();
    roots.iter().find_map(|r| find(r, &path)).map(|n| n.string_value())
}

/// A name and its abbreviations, without the points that mark them.
fn names(roots: &[Node], group: &str, context: &str, width: &str, item: &str, key: &str) -> Result<String, String> {
    let item = format!("{item}:{key}");
    let get =
        |ctx: &str, w: &str| calendar(roots, &[group, &format!("{context}:{ctx}"), &format!("{width}:{w}"), &item]);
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

/// Checks that a rule has only the syntax that Nimloth implements, and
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

/// Corrects Polish ordinal numbers of the CLDR, which are misspelled there:
/// `piętdziesiąty` for `pięćdziesiąty` (50), and `dwudziesto dwoma tysięczny`
/// for `dwudziestodwutysięczny` (22,000). Fails when the rules change.
fn correct_polish(sets: &mut [RuleSet]) -> Result<(), String> {
    const ONES: &str = "[ >%%spellout-cardinal-masculine-instrumental-ones> ]";
    let (mut tens, mut thousands) = (0, 0);
    for set in sets {
        if set.name == "%%ordinal-thousands-isolated" {
            for (_, _, body) in set.rules.iter_mut().filter(|r| r.2.contains(ONES)) {
                *body = body.replace(ONES, "[>>]");
                thousands += 1;
            }
            set.rules.insert(0, (1, 1, "jedno".to_owned()));
        }
        let Some(i) = set.rules.iter().position(|(base, _, body)| *base == 20 && body.starts_with("<%%ordinal-tens<"))
        else {
            continue;
        };
        let body = &set.rules[i].2;
        let ending = body.split_once("other{").and_then(|(_, rest)| rest.split_once("})$"));
        let (ending, rest) = ending.ok_or_else(|| format!("unknown rule for tens {body:?}"))?;
        let body = format!("<%spellout-cardinal-feminine<{ending}{rest}");
        set.rules.insert(i + 1, (50, 10, body));
        tens += 1;
    }
    if tens == 11 && thousands == 12 { Ok(()) } else { Err(format!("pl: corrected {tens} and {thousands} rules")) }
}

/// Corrects the Danish ordinal numbers from 21 to 49: `etogtyvende` for
/// `enogtyvende`.
fn correct_danish(sets: &mut [RuleSet]) -> Result<(), String> {
    let mut corrected = 0;
    for set in sets.iter_mut().filter(|s| s.name.starts_with("%spellout-ordinal")) {
        for (_, _, body) in set.rules.iter_mut().filter(|r| matches!(r.0, 20 | 30 | 40)) {
            for wrong in ["[>%spellout-numbering>", "[>%spellout-cardinal-neuter>"] {
                if body.starts_with(wrong) {
                    *body = body.replacen(wrong, "[>%spellout-cardinal-common>", 1);
                    corrected += 1;
                }
            }
        }
    }
    if corrected == 6 { Ok(()) } else { Err(format!("da: corrected {corrected} rules")) }
}

/// Corrects the Norwegian ordinal number 20: `tjueende` for `tjuende`.
fn correct_norwegian(sets: &mut [RuleSet]) -> Result<(), String> {
    let mut corrected = 0;
    for set in sets.iter_mut().filter(|s| s.name.starts_with("%spellout-ordinal")) {
        if let Some(i) = set.rules.iter().position(|(base, _, body)| *base == 20 && body.starts_with("tjue>%%ord-")) {
            set.rules[i].0 = 21;
            set.rules.insert(i, (20, 10, "tjuende".to_owned()));
            corrected += 1;
        }
    }
    if corrected == 4 { Ok(()) } else { Err(format!("no: corrected {corrected} rules")) }
}

/// Drops sets that only rules for fractions use, which Nimloth does not need.
fn prune(sets: &mut Vec<RuleSet>) -> Result<(), String> {
    let mut used = BTreeSet::new();
    let mut open: Vec<&RuleSet> = sets.iter().filter(|s| !s.name.starts_with("%%")).collect();
    while let Some(set) = open.pop() {
        if !used.insert(set.name.clone()) {
            continue;
        }
        for (_, _, body) in &set.rules {
            for name in references(body)? {
                open.extend(sets.iter().find(|s| s.name == name));
            }
        }
    }
    sets.retain(|s| used.contains(&s.name));
    Ok(())
}

fn language(
    out: &mut String,
    dir: &Path,
    (code, files): (&str, &[&str]),
    root: &(Node, Vec<RuleSet>),
) -> Result<(), String> {
    let mains: Vec<Node> = files.iter().map(|f| read(dir, "main", f)).collect::<Result<_, _>>()?;
    let mut all = mains.clone();
    all.push(root.0.clone());
    let _ = writeln!(out, "    Language {{\n        code: {code:?},\n        months: [");
    for month in 1..=12 {
        let name = names(&mains, "months", "monthContext", "monthWidth", "month", &month.to_string())?;
        let _ = writeln!(out, "            {name},");
    }
    out.push_str("        ],\n        days: [\n");
    for day in DAYS {
        let name = names(&mains, "days", "dayContext", "dayWidth", "day", day)?;
        let _ = writeln!(out, "            {name},");
    }
    out.push_str("        ],\n");
    let period = |key: &str| {
        let path = ["dayPeriods", "dayPeriodContext:format", "dayPeriodWidth:abbreviated", key];
        calendar(&all, &path).ok_or(format!("no {key}"))
    };
    let _ = writeln!(out, "        halves: [{:?}, {:?}],", period("dayPeriod:am")?, period("dayPeriod:pm")?);
    let era = |key: &str| {
        let path = ["eras", "eraAbbr", key];
        calendar(&all, &path).ok_or(format!("no {key}"))
    };
    let _ = writeln!(out, "        eras: [{:?}, {:?}],", era("era:0")?, era("era:1")?);
    let common = |key: &str| {
        all.iter().find_map(|r| {
            let path: Vec<&str> = CALENDAR.iter().copied().chain(["eras", "eraAbbr"]).collect();
            let eras: Vec<Node> =
                elements(&find(r, &path)?).filter(|e| attribute(e, "type").as_deref() == Some(key)).collect();
            let variant = eras.iter().find(|e| attribute(e, "alt").as_deref() == Some("variant"));
            variant.or(eras.first()).map(|e| e.string_value())
        })
    };
    let no = || "no common era".to_owned();
    let _ =
        writeln!(out, "        common_eras: [{:?}, {:?}],", common("0").ok_or_else(no)?, common("1").ok_or_else(no)?);
    out.push_str("        calendars: &[\n");
    for calendar in CALENDARS {
        other_calendar(out, &all, calendar)?;
    }
    out.push_str("        ],\n");
    let mut sets: Vec<RuleSet> = Vec::new();
    for file in files {
        for set in rule_sets(&read(dir, "rbnf", file)?.string_value())? {
            if !sets.iter().any(|s| s.name == set.name) {
                sets.push(set);
            }
        }
    }
    if !sets.iter().any(|s| s.name == "%digits-ordinal") {
        let inherited = root.1.iter().find(|s| s.name == "%digits-ordinal").ok_or("no digits-ordinal")?;
        sets.push(RuleSet { name: inherited.name.clone(), rules: inherited.rules.clone() });
    }
    match code {
        "da" => correct_danish(&mut sets)?,
        "nn" | "no" => correct_norwegian(&mut sets)?,
        "pl" => correct_polish(&mut sets)?,
        _ => {}
    }
    prune(&mut sets)?;
    out.push_str("        rule_sets: &[\n");
    for set in &sets {
        if !set.name.starts_with("%%") && set.rules.first().is_none_or(|r| r.0 > 1) {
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
         //! Regenerate with `cargo run -p nimloth-unicode-gen -- --languages <CLDR common directory> <this file>`.\n//!\n\
         //! Copyright (c) 1991-2026 Unicode, Inc. Unicode License V3,\n\
         //! see LICENSES/Unicode-3.0.txt and THIRD-PARTY.md.\n\n\
         use super::{CalendarNames, Language, Name, Rule, RuleSet};\n\n\
         /// Sorted by code.\n\
         pub static LANGUAGES: &[Language] = &[\n",
    );
    for entry in LANGUAGES {
        language(&mut out, dir, entry, &root)?;
    }
    out.push_str("];\n");
    Ok(out)
}
