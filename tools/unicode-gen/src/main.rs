//! Generates `crates/nimloth-functions/src/unicode/tables.rs` from Unicode
//! Character Database data.
//!
//! Usage: `nimloth-unicode-gen <ucd-dir> <output.rs>`
//!
//! `<ucd-dir>` holds the files of `UCD.zip` from a Unicode release
//! (<https://www.unicode.org/Public/>); `UnicodeData.txt`, `Blocks.txt`,
//! `DerivedNormalizationProps.txt`, `SpecialCasing.txt` and
//! `DerivedCoreProperties.txt` are used (UAX #44). Nimloth reads no data
//! at run time; the generated file is committed.
//!
//! `nimloth-unicode-gen --ducet <allkeys.txt> <output.rs>` generates
//! `crates/nimloth-functions/src/unicode/ducet.rs` from the Default Unicode
//! Collation Element Table (<https://www.unicode.org/Public/UCA/>).
//!
//! `nimloth-unicode-gen --zones <tzdb directory> <output.rs>` generates
//! `crates/nimloth-functions/src/zones/table.rs` from a release of the IANA
//! time zone database (<https://www.iana.org/time-zones>, `tzdb-*.tar.lz`).
//!
//! `nimloth-unicode-gen --languages <CLDR common directory> <output.rs>`
//! generates `crates/nimloth-functions/src/languages/table.rs` from a release of
//! the Common Locale Data Repository (<https://www.unicode.org/Public/cldr/>).
//!
//! `nimloth-unicode-gen --collations <CLDR common directory> <ucd-dir>
//! <allkeys.txt> <output.rs>` generates
//! `crates/nimloth-functions/src/unicode/tailorings.rs` from the same and
//! `Scripts.txt` and `PropertyValueAliases.txt` of `UCD.zip`.
//!
//! `nimloth-unicode-gen --encodings <directory> <output.rs>` generates
//! `crates/nimloth-xml/src/encodings/tables.rs` from the files `index-*.txt` of
//! the Encoding Standard (<https://encoding.spec.whatwg.org/>).

#![forbid(unsafe_code)]

mod cases;
mod collations;
mod ducet;
mod encodings;
mod languages;
mod zones;

use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;

/// The 30 general categories, in the order used by the generated table.
const CATEGORIES: [&str; 30] = [
    "Lu", "Ll", "Lt", "Lm", "Lo", "Mn", "Mc", "Me", "Nd", "Nl", "No", "Pc", "Pd", "Ps", "Pe", "Pi", "Pf", "Po", "Sm",
    "Sc", "Sk", "So", "Zs", "Zl", "Zp", "Cc", "Cf", "Cs", "Co", "Cn",
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let (generated, out) = match &args[1..] {
        [option, table, out] if option == "--ducet" => {
            let text = std::fs::read_to_string(table).map_err(|e| format!("cannot read {table}: {e}"));
            (text.and_then(|t| ducet::generate(&t)), out)
        }
        [option, dir, out] if option == "--zones" => (zones::generate(Path::new(dir)), out),
        [option, dir, out] if option == "--encodings" => (encodings::generate(Path::new(dir)), out),
        [option, dir, out] if option == "--languages" => (languages::generate(Path::new(dir)), out),
        [option, cldr, ucd, allkeys, out] if option == "--collations" => {
            (collations::generate(Path::new(cldr), Path::new(ucd), Path::new(allkeys)), out)
        }
        [dir, out] => (generate(Path::new(dir)), out),
        _ => {
            eprintln!("usage: nimloth-unicode-gen <ucd-dir> <output.rs>");
            eprintln!("       nimloth-unicode-gen --ducet <allkeys.txt> <output.rs>");
            eprintln!("       nimloth-unicode-gen --zones <tzdb directory> <output.rs>");
            eprintln!("       nimloth-unicode-gen --encodings <directory> <output.rs>");
            eprintln!("       nimloth-unicode-gen --languages <CLDR common directory> <output.rs>");
            eprintln!(
                "       nimloth-unicode-gen --collations <CLDR common directory> <ucd-dir> <allkeys.txt> <output.rs>"
            );
            return ExitCode::from(2);
        }
    };
    match generated {
        Ok(text) => match std::fs::write(out, text) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("cannot write {out}: {e}");
                ExitCode::FAILURE
            }
        },
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn read(dir: &Path, name: &str) -> Result<String, String> {
    std::fs::read_to_string(dir.join(name)).map_err(|e| format!("cannot read {name}: {e}"))
}

fn hex(s: &str) -> Result<u32, String> {
    u32::from_str_radix(s.trim(), 16).map_err(|_| format!("bad code point {s:?}"))
}

/// A code point, or a range `first..last`.
fn range(s: &str) -> Result<(u32, u32), String> {
    match s.split_once("..") {
        Some((a, b)) => Ok((hex(a)?, hex(b)?)),
        None => hex(s).map(|c| (c, c)),
    }
}

/// The fields of a data line without its comment; `None` if nothing is left.
fn fields(line: &str) -> Option<Vec<&str>> {
    let line = line.split('#').next().unwrap_or("").trim();
    (!line.is_empty()).then(|| line.split(';').map(str::trim).collect())
}

/// A line of `UnicodeData.txt`, or two for the ends of a range.
struct Characters<'a> {
    first: u32,
    last: u32,
    category: &'a str,
    class: u8,
    decomposition: &'a str,
    /// The simple case mappings, empty for the character itself.
    upper: &'a str,
    lower: &'a str,
}

fn unicode_data(text: &str) -> Result<Vec<Characters<'_>>, String> {
    let mut out: Vec<Characters<'_>> = Vec::new();
    // Set between the two lines of a range.
    let mut open = false;
    for line in text.lines().filter(|l| !l.is_empty()) {
        let fields: Vec<&str> = line.split(';').collect();
        let [code, name, category, class, _, decomposition, _, _, _, _, _, _, upper, lower, _] = fields.as_slice()
        else {
            return Err(format!("too few fields in {line:?}"));
        };
        let code = hex(code)?;
        let previous = out.last_mut();
        if previous.as_ref().is_some_and(|p| code <= p.last) {
            return Err(format!("{code:X} is out of order"));
        }
        if open != name.ends_with(", Last>") {
            return Err(format!("incomplete range at {code:X}"));
        }
        if let (true, Some(range)) = (open, previous) {
            range.last = code;
            open = false;
            continue;
        }
        open = name.ends_with(", First>");
        let class = class.parse().map_err(|_| format!("bad class {class}"))?;
        out.push(Characters { first: code, last: code, category, class, decomposition, upper, lower });
    }
    if open { Err("incomplete range at the end".to_owned()) } else { Ok(out) }
}

/// The version in the first line of a file, such as `# Blocks-18.0.0.txt`.
fn version(text: &str) -> Result<&str, String> {
    let line = text.lines().next().unwrap_or("");
    line.rsplit_once('-')
        .and_then(|(_, rest)| rest.strip_suffix(".txt"))
        .filter(|v| v.split('.').count() == 3 && v.chars().all(|c| c.is_ascii_digit() || c == '.'))
        .ok_or_else(|| format!("no version in {line:?}"))
}

fn ch(cp: u32) -> String {
    format!("'\\u{{{cp:X}}}'")
}

fn generate(dir: &Path) -> Result<String, String> {
    let (blocks, data) = (read(dir, "Blocks.txt")?, read(dir, "UnicodeData.txt")?);
    let properties = read(dir, "DerivedNormalizationProps.txt")?;
    let (special, core) = (read(dir, "SpecialCasing.txt")?, read(dir, "DerivedCoreProperties.txt")?);
    // UnicodeData.txt does not tell its version.
    let unicode = version(&blocks)?;
    for other in [&properties, &special, &core] {
        let other = version(other)?;
        if other != unicode {
            return Err(format!("files of the versions {unicode} and {other}"));
        }
    }
    let version = unicode;
    let characters = unicode_data(&data)?;
    let mut o = String::new();
    let _ = writeln!(o, "//! Unicode {version} property tables. GENERATED by tools/unicode-gen — do not edit.");
    let _ = writeln!(o, "//!");
    let _ = writeln!(o, "//! Regenerate with `cargo run -p nimloth-unicode-gen -- <ucd-dir> <this file>`.");
    let _ = writeln!(o);
    let _ = writeln!(o, "/// The Unicode version these tables were generated from.");
    let _ = writeln!(o, "pub const UNICODE_VERSION: &str = \"{version}\";");
    let _ = writeln!(o);

    // General categories: a complete partition of the code space, as
    // (first code point, category index) pairs.
    let _ = writeln!(o, "/// Two-letter general category names, indexed by the values in [`GENERAL_CATEGORY`].");
    let _ = writeln!(o, "pub const CATEGORY_NAMES: [&str; 30] = {CATEGORIES:?};");
    let cn = CATEGORIES.iter().position(|c| *c == "Cn").unwrap_or(29);
    let mut starts: Vec<(u32, usize)> = Vec::new();
    let mut next = 0u32;
    for c in &characters {
        let (s, v) = (c.first, c.category);
        if s > next {
            starts.push((next, cn));
        }
        let idx = CATEGORIES.iter().position(|c| *c == v).ok_or_else(|| format!("unknown category {v}"))?;
        starts.push((s, idx));
        next = c.last + 1;
    }
    if next <= 0x10FFFF {
        starts.push((next, cn));
    }
    starts.dedup_by(|b, a| a.1 == b.1);
    let _ = writeln!(o, "/// `(first code point, category)`: each entry extends to the next one.");
    let _ = writeln!(o, "pub static GENERAL_CATEGORY: &[(u32, u8)] = &[");
    for (s, c) in &starts {
        let _ = writeln!(o, "    (0x{s:X}, {c}),");
    }
    let _ = writeln!(o, "];\n");

    // Blocks.
    let _ = writeln!(o, "/// `(first, last, name)` for every Unicode block.");
    let _ = writeln!(o, "pub static BLOCKS: &[(u32, u32, &str)] = &[");
    for f in blocks.lines().filter_map(fields) {
        let [code, name] = f.as_slice() else { return Err(format!("unexpected fields {f:?}")) };
        let (a, b) = range(code)?;
        let _ = writeln!(o, "    (0x{a:X}, 0x{b:X}, {name:?}),");
    }
    let _ = writeln!(o, "];\n");

    // Canonical combining classes (non-zero only).
    let mut classes: Vec<(u32, u32, u8)> = Vec::new();
    for c in characters.iter().filter(|c| c.class != 0) {
        match classes.last_mut() {
            Some((_, last, class)) if *last + 1 == c.first && *class == c.class => *last = c.last,
            _ => classes.push((c.first, c.last, c.class)),
        }
    }
    let _ = writeln!(o, "/// `(first, last, class)` for code points with a non-zero canonical combining class.");
    let _ = writeln!(o, "pub static COMBINING_CLASS: &[(u32, u32, u8)] = &[");
    for (s, e, v) in classes {
        let _ = writeln!(o, "    (0x{s:X}, 0x{e:X}, {v}),");
    }
    let _ = writeln!(o, "];\n");

    // Decompositions (Hangul syllables are algorithmic and not listed).
    let mut entries = Vec::new();
    let mut data: Vec<u32> = Vec::new();
    for c in characters.iter().filter(|c| !c.decomposition.is_empty()) {
        // A tag such as `<font>` stands for a compatibility mapping.
        let (compat, mapping) = match c.decomposition.strip_prefix('<') {
            Some(rest) => (true, rest.split_once('>').map(|x| x.1).unwrap_or("")),
            None => (false, c.decomposition),
        };
        let cps: Vec<u32> = mapping.split_whitespace().map(hex).collect::<Result<_, _>>()?;
        if cps.is_empty() {
            return Err(format!("empty decomposition at {:X}", c.first));
        }
        entries.push((c.first, data.len(), cps.len(), compat));
        data.extend(&cps);
    }
    let _ = writeln!(o, "/// `(code point, offset into DECOMPOSITION_DATA, length, compatibility)`.");
    let _ = writeln!(o, "pub static DECOMPOSITION: &[(u32, u16, u8, bool)] = &[");
    for (cp, off, len, compat) in &entries {
        let _ = writeln!(o, "    (0x{cp:X}, {off}, {len}, {compat}),");
    }
    let _ = writeln!(o, "];\n");
    let _ = writeln!(o, "/// The decomposition mappings referenced by [`DECOMPOSITION`].");
    let _ = writeln!(o, "pub static DECOMPOSITION_DATA: &[char] = &[");
    for chunk in data.chunks(8) {
        let items: Vec<String> = chunk.iter().map(|c| ch(*c)).collect();
        let _ = writeln!(o, "    {},", items.join(", "));
    }
    let _ = writeln!(o, "];\n");

    // Full composition exclusions.
    let mut exclusions: Vec<(u32, u32)> = Vec::new();
    for f in properties.lines().filter_map(fields).filter(|f| f.get(1) == Some(&"Full_Composition_Exclusion")) {
        let (a, b) = range(f[0])?;
        match exclusions.last_mut() {
            Some((_, last)) if *last + 1 == a => *last = b,
            _ => exclusions.push((a, b)),
        }
    }
    if exclusions.is_empty() {
        return Err("no composition exclusions".to_owned());
    }
    let _ = writeln!(o, "/// `(first, last)` ranges of the Full_Composition_Exclusion property.");
    let _ = writeln!(o, "pub static COMPOSITION_EXCLUSIONS: &[(u32, u32)] = &[");
    for (a, b) in exclusions {
        let _ = writeln!(o, "    (0x{a:X}, 0x{b:X}),");
    }
    let _ = writeln!(o, "];");
    if data.len() > usize::from(u16::MAX) {
        return Err("decomposition data too large".into());
    }
    cases::generate(&mut o, &characters, &special, &core)?;
    Ok(o)
}
