//! Generates `crates/nimloth-functions/src/unicode/tailorings.rs`: the
//! collation rules of languages from `collation/*.xml` of the Unicode Common
//! Locale Data Repository (UTS #35 Part 5), and which primary weights of the
//! Default Unicode Collation Element Table belong to which script, from
//! `Scripts.txt` and `PropertyValueAliases.txt` of the Unicode Character
//! Database.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use nimloth_xdm::{Node, NodeKind};
use nimloth_xml::{ParseOptions, parse_document};

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn hex(s: &str) -> Result<u32, String> {
    u32::from_str_radix(s.trim(), 16).map_err(|_| format!("bad code point {s:?}"))
}

/// The fields of the data lines.
fn lines(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(|l| l.split(';').map(str::trim).collect())
}

/// Ranges of characters with their script.
fn scripts(dir: &Path) -> Result<Vec<(u32, u32, String)>, String> {
    let aliases = read(&dir.join("PropertyValueAliases.txt"))?;
    let codes: BTreeMap<&str, &str> =
        lines(&aliases).filter(|f| f[0] == "sc" && f.len() > 2).map(|f| (f[2], f[1])).collect();
    let mut out = Vec::new();
    for fields in lines(&read(&dir.join("Scripts.txt"))?) {
        let [range, name] = fields[..] else { return Err(format!("bad line in Scripts.txt: {fields:?}")) };
        let (first, last) = range.split_once("..").unwrap_or((range, range));
        let code = match *codes.get(name).ok_or_else(|| format!("no code of the script {name}"))? {
            // These are sorted among each other.
            "Hira" | "Hrkt" => "Kana",
            code => code,
        };
        out.push((hex(first)?, hex(last)?, code.to_owned()));
    }
    out.sort();
    Ok(out)
}

/// The first primary weight of every script and its code, in order.
fn groups(allkeys: &str, scripts: &[(u32, u32, String)]) -> Result<Vec<(u32, String)>, String> {
    let script = |c: u32| {
        let i = scripts.partition_point(|r| r.0 <= c).checked_sub(1)?;
        (c <= scripts[i].1).then_some(scripts[i].2.as_str())
    };
    let mut primaries: BTreeMap<u32, BTreeSet<&str>> = BTreeMap::new();
    let mut implicit: BTreeMap<u32, &str> = BTreeMap::new();
    for line in allkeys.lines() {
        let line = line.split('#').next().unwrap_or("");
        if let Some(rest) = line.strip_prefix("@implicitweights") {
            let (range, base) = rest.split_once(';').ok_or("bad @implicitweights")?;
            let first = hex(range.split("..").next().unwrap_or_default())?;
            implicit.entry(hex(base)?).or_insert(script(first).ok_or("no script of implicit weights")?);
            continue;
        }
        let Some((characters, weights)) = line.split_once(';') else { continue };
        let (characters, weights) = (characters.trim(), weights.trim());
        // Only characters with a single element tell their script.
        if characters.contains(' ') || characters.starts_with('@') || weights.matches('[').count() != 1 {
            continue;
        }
        let primary = hex(weights.get(2..6).ok_or("bad weights")?)?;
        if let Some(script) = script(hex(characters)?).filter(|s| !matches!(*s, "Zyyy" | "Zinh" | "Zzzz")) {
            primaries.entry(primary).or_default().insert(script);
        }
    }
    let digit = allkeys
        .lines()
        .find_map(|l| l.strip_prefix("0039 ")?.split('.').nth(1))
        .ok_or("the table has no digits")
        .and_then(|p| u32::from_str_radix(p, 16).map_err(|_| "bad weight of a digit"))?;
    let latin = allkeys
        .lines()
        .find_map(|l| l.strip_prefix("0061 ")?.split('.').nth(1))
        .ok_or("the table has no letters")
        .and_then(|p| u32::from_str_radix(p, 16).map_err(|_| "bad weight of a letter"))?;
    let mut out: Vec<(u32, String)> = Vec::new();
    for (primary, scripts) in primaries.range(latin..) {
        let mut scripts = scripts.iter();
        let (Some(script), None) = (scripts.next(), scripts.next()) else {
            return Err(format!("several scripts have the primary weight {primary:X}"));
        };
        if out.last().is_some_and(|(_, last)| last == script) {
            continue;
        }
        if out.iter().any(|(_, s)| s == script) {
            return Err(format!("the weights of the script {script} are not together"));
        }
        out.push((*primary, (*script).to_owned()));
    }
    if digit >= latin {
        return Err("digits do not precede letters".into());
    }
    for (base, script) in implicit {
        if out.last().is_none_or(|(_, last)| last != script) {
            out.push((base, script.to_owned()));
        }
    }
    Ok(out)
}

/// Replaces escapes, and removes comments, needless white space and
/// marks of direction, as ICU does when it reads rules.
fn clean(rules: &str) -> Result<String, String> {
    let mut out = String::with_capacity(rules.len());
    let mut chars = rules.chars().peekable();
    let mut quoted = false;
    let mut space = false;
    while let Some(mut c) = chars.next() {
        if c == '#' && !quoted {
            chars.by_ref().find(|c| *c == '\n');
            space = true;
            continue;
        }
        let white = |c: char| c.is_ascii_whitespace() || matches!(c, '\u{200E}' | '\u{200F}');
        if !quoted && white(c) {
            space = true;
            continue;
        }
        if c == '\'' {
            quoted = !quoted;
        } else if c == '\\' {
            let length = match chars.next() {
                Some('u') => 4,
                Some('U') => 8,
                Some('\\') if quoted => 0,
                other => return Err(format!("unknown escape {other:?}")),
            };
            let code: String = chars.by_ref().take(length).collect();
            if length > 0 {
                c = char::from_u32(hex(&code)?).ok_or_else(|| format!("bad character {code}"))?;
                if !quoted && (c.is_ascii_punctuation() || white(c)) {
                    return Err(format!("syntax character {c:?} in an escape"));
                }
            }
        }
        // A space ends a string, but says nothing next to an operator.
        let operator = |c: char| matches!(c, '&' | '<' | '=' | '[' | ']' | '*' | '|' | '/');
        if std::mem::take(&mut space) && !out.ends_with(operator) && !(operator(c) && c != '[') && !out.is_empty() {
            out.push(' ');
        }
        out.push(c);
    }
    if quoted { Err("unfinished quotation".into()) } else { Ok(out) }
}

fn descendants(node: &Node, name: &str, out: &mut Vec<Node>) {
    for child in node.children().filter(|c| c.kind() == NodeKind::Element) {
        if child.name().is_some_and(|n| n.local_name() == name) {
            out.push(child);
        } else {
            descendants(&child, name, out);
        }
    }
}

pub fn generate(cldr: &Path, ucd: &Path, allkeys: &Path) -> Result<String, String> {
    let mut files: Vec<_> = std::fs::read_dir(cldr.join("collation"))
        .map_err(|e| format!("cannot read the collations: {e}"))?
        .filter_map(|f| f.ok().map(|f| f.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "xml"))
        .collect();
    files.sort();
    // The languages with their usual order, and the rules.
    let mut languages: Vec<(String, String)> = Vec::new();
    let mut rules: BTreeMap<(String, String), String> = BTreeMap::new();
    for path in files {
        let language = path.file_stem().and_then(|s| s.to_str()).ok_or("bad name of a file")?.replace('_', "-");
        let language = if language == "root" { "und".to_owned() } else { language.to_ascii_lowercase() };
        let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let document =
            parse_document(&bytes, &ParseOptions::default()).map_err(|e| format!("{}: {e}", path.display()))?;
        let (mut usual, mut collations) = (Vec::new(), Vec::new());
        descendants(&document.root(), "defaultCollation", &mut usual);
        descendants(&document.root(), "collation", &mut collations);
        let usual = usual.first().map_or_else(|| "standard".to_owned(), |n| n.string_value().trim().to_owned());
        for collation in collations {
            // Proposals, and shorter lists of Han characters.
            if collation.attribute(None, "alt").is_some() {
                continue;
            }
            let kind = collation.attribute(None, "type").ok_or("a collation has no type")?.string_value();
            let mut parts = Vec::new();
            descendants(&collation, "cr", &mut parts);
            let text: String = parts.iter().map(Node::string_value).collect();
            let text = clean(&text).map_err(|e| format!("{language} {kind}: {e}"))?;
            if !text.is_empty() {
                rules.insert((language.clone(), kind), text);
            }
        }
        languages.push((language, usual));
    }
    languages.sort();
    let mut out = String::from(
        "//! Collation rules of languages, from the Unicode CLDR 49, and scripts of primary\n\
         //! weights, from the Unicode Character Database 18.0.0. GENERATED by\n\
         //! tools/unicode-gen — do not edit.\n//!\n\
         //! Regenerate with `cargo run -p nimloth-unicode-gen -- --collations <CLDR common directory>\n\
         //! <ucd-dir> <allkeys.txt> <this file>`.\n//!\n\
         //! Copyright (c) 1991-2026 Unicode, Inc. Unicode License V3,\n\
         //! see LICENSES/Unicode-3.0.txt and THIRD-PARTY.md.\n\n\
         /// The first primary weight of each script with its code. Digits and what\n\
         /// precedes them come before.\n\
         pub static SCRIPTS: &[(u16, &str)] = &[\n",
    );
    for (primary, script) in groups(&read(allkeys)?, &scripts(ucd)?)? {
        let _ = writeln!(out, "    (0x{primary:X}, {script:?}),");
    }
    out.push_str(
        "];\n\n/// The languages of the CLDR, sorted, and the kinds of their usual orders.\n\
         pub static LANGUAGES: &[(&str, &str)] = &[\n",
    );
    for (language, usual) in languages {
        let _ = writeln!(out, "    ({language:?}, {usual:?}),");
    }
    let _ = writeln!(
        out,
        "];\n\n/// Languages, kinds and rules, sorted. What is missing has the order of the table.\n\
         pub static RULES: [(&str, &str, &str); {}] = [",
        rules.len()
    );
    for ((language, kind), text) in rules {
        let _ = writeln!(out, "    ({language:?}, {kind:?}, {text:?}),");
    }
    out.push_str("];\n");
    Ok(out)
}
