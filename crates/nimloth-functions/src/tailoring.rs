//! Orders of languages: the collation rules of the Unicode CLDR (UTS #35
//! Part 5) applied to the Default Unicode Collation Element Table, and the
//! reordering of scripts (ADR 0019).
//!
//! A rule puts a string directly after another one, with a difference at some
//! level. Its weight at that level gets the number of the root weight it
//! follows and a place among all that were put after the same one
//! (see [`Weights`]).

use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

use crate::uca::{self, Alternate, Weights};
use crate::unicode::{self, NormalizationForm, ducet, tailorings};

/// The weights of the second and third level that most characters have.
const COMMON: [u64; 2] = [uca::weight(0x20), uca::weight(2)];

/// The greatest weight of the third level in the table.
const MAX_TERTIARY: u16 = 0x1F;

/// What has no weight in the table, but precedes all ideographs: where
/// `[last regular]` is.
const BEFORE_HAN: u16 = 0xFB3F;
/// The first implicit weight.
const FIRST_IMPLICIT: u16 = 0xFB00;
/// The first implicit weight of characters that are not assigned.
const UNASSIGNED: u16 = 0xFBC0;

/// In a place: what was put directly before the first weight of a script. It
/// comes after everything that follows the weight before, and belongs to the
/// script.
const START: u64 = 0x8_0000;

/// What a rule maps to its string if the text before it ends with `prefix`.
#[derive(Debug)]
struct Mapping {
    prefix: Vec<char>,
    elements: Vec<Weights>,
}

/// Settings that rules may contain, which parameters of the URI override.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub strength: Option<u8>,
    pub alternate: Option<Alternate>,
    pub backwards: Option<bool>,
    pub case_level: Option<bool>,
    /// `Some(None)`: `off`.
    pub upper_first: Option<Option<bool>>,
    pub reorder: Option<Reordering>,
}

/// The compiled rules of a language.
#[derive(Default)]
pub(crate) struct Tailoring {
    /// The decomposed strings with rules, and all of their beginnings.
    strings: HashMap<Vec<char>, Vec<Mapping>>,
    /// Characters whose contractions in the table do not count.
    suppressed: BTreeSet<char>,
    pub settings: Settings,
    /// Whether there are differences at the fourth level.
    pub quaternary: bool,
}

/// There is one for each entry of the table of rules.
impl PartialEq for Tailoring {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Tailoring {}

impl std::fmt::Debug for Tailoring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tailoring({} strings)", self.strings.len())
    }
}

impl Tailoring {
    /// Whether some string with a rule starts with `key`.
    pub fn is_start(&self, key: &[char]) -> bool {
        self.strings.contains_key(key)
    }

    /// The elements of `key` after the text `before`, if a rule has it.
    pub fn get<'a>(&self, key: &[char], before: impl Iterator<Item = char> + Clone + 'a) -> Option<&[Weights]> {
        let mappings = self.strings.get(key)?;
        // Those with the longest prefix come first.
        mappings
            .iter()
            .find(|m| {
                let mut text = before.clone();
                m.prefix.iter().rev().all(|c| text.next() == Some(*c))
            })
            .map(|m| m.elements.as_slice())
    }

    pub fn suppresses(&self, c: char) -> bool {
        self.suppressed.contains(&c)
    }
}

/// An order of scripts: for the first weight of each group, what is added to
/// the weights of the group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reordering(Vec<(u16, i32)>);

/// The groups that are no scripts.
const SPECIAL: [&str; 5] = ["space", "punct", "symbol", "currency", "digit"];

impl Reordering {
    /// From the codes of scripts (`Cyrl`) and of the special groups. Those
    /// come first if they are not mentioned; what else is not mentioned comes
    /// last, or where `others` is. `None` if a code is unknown or repeated.
    pub fn new<'a>(codes: impl Iterator<Item = &'a str>) -> Option<Reordering> {
        // Name, first weight and number of weights of all groups.
        let starts = [ducet::FIRST_VARIABLE, ducet::PUNCTUATION, ducet::SYMBOL, ducet::CURRENCY, ducet::DIGIT];
        let mut groups: Vec<(&str, u16)> = SPECIAL.into_iter().zip(starts).collect();
        // The weight before those of the ideographs belongs to them.
        groups.extend(tailorings::SCRIPTS.iter().map(|(first, code)| (*code, *first)));
        groups.push(("Hani", BEFORE_HAN));
        let end = |i: usize| groups.get(i + 1).map_or(UNASSIGNED, |g| g.1);
        let (mut first, mut last) = (Vec::new(), Vec::new());
        let mut others = false;
        for code in codes {
            if code.eq_ignore_ascii_case("others") || code.eq_ignore_ascii_case("Zzzz") {
                if std::mem::replace(&mut others, true) {
                    return None;
                }
                continue;
            }
            let code = match code.to_ascii_lowercase().as_str() {
                "hira" | "hrkt" => "Kana",
                "hans" | "hant" => "Hani",
                _ => code,
            };
            let i = groups.iter().position(|g| g.0.eq_ignore_ascii_case(code))?;
            if first.contains(&i) || last.contains(&i) {
                return None;
            }
            if others { &mut last } else { &mut first }.push(i);
        }
        let unmentioned = |i: &usize| !first.contains(i) && !last.contains(i);
        let special = (0..SPECIAL.len()).filter(unmentioned);
        let scripts = (SPECIAL.len()..groups.len()).filter(unmentioned);
        let order: Vec<usize> =
            special.chain(first.iter().copied()).chain(scripts).chain(last.iter().copied()).collect();
        let mut offsets = Vec::with_capacity(groups.len());
        let mut next = i32::from(ducet::FIRST_VARIABLE);
        for i in order {
            let start = groups[i].1;
            offsets.push((start, next - i32::from(start)));
            // There is a gap between the table and the implicit weights.
            let length = i32::from(end(i)) - i32::from(start);
            next += if end(i) == FIRST_IMPLICIT { length.min(0x1000) } else { length };
        }
        offsets.sort_unstable();
        Some(Reordering(offsets))
    }

    /// The weight of the first level in this order.
    pub fn apply(&self, weight: u64) -> u64 {
        let root = uca::root(weight);
        if root >= UNASSIGNED {
            return weight;
        }
        let group = if uca::place(weight) & START != 0 { root + 1 } else { root };
        let i = self.0.partition_point(|(start, _)| *start <= group);
        let Some((_, offset)) = i.checked_sub(1).and_then(|i| self.0.get(i)) else { return weight };
        uca::weight((i32::from(root) + offset) as u16) | uca::place(weight)
    }
}

/// Where a language is in the tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Order {
    /// That of the table.
    Root,
    Rules(usize),
}

impl Order {
    /// The order for a language tag, which may ask for a certain one
    /// (`de-u-co-phonebk`), and whether it is exactly what was asked for.
    pub fn find(tag: &str) -> (Order, bool) {
        let tag = tag.trim().to_ascii_lowercase();
        let (language, extension) = tag.split_once("-u-").unwrap_or((&tag, ""));
        let mut exact = true;
        let mut kind = None;
        // Only `co` of the extensions is supported; the others set what the
        // collation URI has parameters for.
        let mut extensions = extension.split('-').filter(|s| !s.is_empty());
        while let Some(key) = extensions.next() {
            match (key, extensions.next()) {
                ("co", Some(value)) if kind.is_none() => kind = Some(value),
                _ => {
                    exact = false;
                    break;
                }
            }
        }
        let kind = kind.map(|kind| match kind {
            "phonebk" => "phonebook",
            "trad" => "traditional",
            "dict" => "dictionary",
            "digitaft" => "digits-after",
            kind => kind,
        });
        if kind == Some("ducet") {
            return (Order::Root, exact);
        }
        let language = canonical(language);
        // `zh-hant-tw`, `zh-hant`, `zh`.
        let ancestors = || {
            std::iter::successors(Some(language.as_str()), |l| l.rsplit_once('-').map(|(parent, _)| parent)).filter_map(
                |l| {
                    let i = tailorings::LANGUAGES.binary_search_by(|(name, _)| (*name).cmp(l)).ok()?;
                    tailorings::LANGUAGES.get(i).copied()
                },
            )
        };
        let Some((_, usual)) = ancestors().next() else { return (Order::Root, false) };
        let rules = |kind: &str| ancestors().find_map(|(language, _)| position(language, kind));
        if let Some(kind) = kind.filter(|k| *k != "standard" && !k.starts_with("private")) {
            match rules(kind).or_else(|| position("und", kind)) {
                Some(i) => return (Order::Rules(i), exact),
                None => exact = false,
            }
        }
        (rules(usual).map_or(Order::Root, Order::Rules), exact)
    }

    /// The compiled rules, compiled when they are first used.
    pub fn tailoring(self) -> Option<&'static Tailoring> {
        static COMPILED: [OnceLock<Option<Tailoring>>; tailorings::RULES.len()] =
            [const { OnceLock::new() }; tailorings::RULES.len()];
        let Order::Rules(i) = self else { return None };
        COMPILED.get(i)?.get_or_init(|| compile(tailorings::RULES.get(i)?.2)).as_ref()
    }
}

fn position(language: &str, kind: &str) -> Option<usize> {
    tailorings::RULES.binary_search_by(|(l, k, _)| (*l, *k).cmp(&(language, kind))).ok()
}

/// Replaces deprecated codes of languages and those of kinds of Norwegian,
/// which share their order, and makes explicit that certain
/// regions write Chinese in traditional characters.
fn canonical(tag: &str) -> String {
    let (language, rest) = tag.split_once('-').unwrap_or((tag, ""));
    let language = match language {
        "iw" => "he",
        "in" => "id",
        "ji" => "yi",
        "mo" => "ro",
        "nb" | "nn" => "no",
        "sh" => "sr-latn",
        "tl" => "fil",
        "yue" if !rest.split('-').any(|s| matches!(s, "hans" | "cn")) => "zh-hant",
        "yue" => "zh",
        "zh" if rest.split('-').next().is_some_and(|s| matches!(s, "tw" | "hk" | "mo")) => "zh-hant",
        language => language,
    };
    if rest.is_empty() { language.to_owned() } else { format!("{language}-{rest}") }
}

/// Compiles the rules of the table. They are all known to be good (there is
/// a test), so there is no need to say what is wrong.
fn compile(rules: &str) -> Option<Tailoring> {
    let mut compiler = Compiler::default();
    compiler.rules(rules, 0)?;
    Some(compiler.finish())
}

/// The four levels.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
enum Level {
    Primary = 1,
    Secondary,
    Tertiary,
    Quaternary,
}

/// The place of inserted weights: after a weight of the table that comes with
/// certain weights of the stronger levels. The last part is that weight.
type Anchor = (Level, [u64; 4]);

/// While rules are compiled, the place of a weight is the number of its node
/// in `next`, so that others can be inserted before it, with `AT_START`
/// instead of [`START`].
const AT_START: u64 = 1 << 31;

/// The number of a node of a weight.
fn node(weight: u64) -> u64 {
    uca::place(weight) & !AT_START
}

#[derive(Default)]
struct Compiler {
    tailoring: Tailoring,
    /// The first node after each weight of the table.
    first: HashMap<Anchor, u64>,
    /// The node after each node, 0 if none. Nodes are counted from 1.
    next: Vec<u64>,
    /// The elements of the last string.
    current: Vec<Weights>,
}

/// A position in the text of rules.
struct Scanner<'a>(std::iter::Peekable<std::str::Chars<'a>>);

impl Scanner<'_> {
    fn skip_space(&mut self) {
        while self.accept(' ') {}
    }

    fn accept(&mut self, c: char) -> bool {
        self.0.next_if_eq(&c).is_some()
    }

    /// A string: until a syntax character or space that is not quoted.
    fn string(&mut self) -> Option<String> {
        self.skip_space();
        let mut out = String::new();
        while let Some(&c) = self.0.peek() {
            if c == '\'' {
                self.0.next();
                if self.accept('\'') {
                    out.push('\'');
                    continue;
                }
                loop {
                    match self.0.next()? {
                        '\'' if self.accept('\'') => out.push('\''),
                        '\'' => break,
                        c => out.push(c),
                    }
                }
            } else if c.is_ascii_punctuation() || c == ' ' {
                break;
            } else {
                out.push(c);
                self.0.next();
            }
        }
        Some(out)
    }

    /// The characters of a list such as `ac-fx`.
    fn characters(&mut self) -> Option<Vec<char>> {
        let mut out: Vec<char> = self.string()?.chars().collect();
        while self.accept('-') {
            let rest = self.string()?;
            let mut rest = rest.chars();
            let (from, to) = (out.pop()?, rest.next()?);
            out.extend(from..=to);
            out.extend(rest);
        }
        Some(out)
    }

    /// The content of brackets, after the opening one.
    fn brackets(&mut self) -> Option<String> {
        let mut out = String::new();
        let mut depth = 1;
        loop {
            let c = self.0.next()?;
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return Some(out);
            }
            out.push(c);
        }
    }
}

fn decompose(s: &str) -> Vec<char> {
    unicode::normalize(s, NormalizationForm::Nfd).chars().collect()
}

/// The strongest level at which the element has a weight.
fn strength(w: &Weights) -> Option<Level> {
    if w.primary != 0 {
        Some(Level::Primary)
    } else if w.secondary != 0 {
        Some(Level::Secondary)
    } else if w.tertiary != 0 {
        Some(Level::Tertiary)
    } else {
        None
    }
}

impl Compiler {
    fn elements(&self, s: &str) -> Vec<Weights> {
        uca::elements(s, false, Some(&self.tailoring)).into_iter().map(|e| e.weights).collect()
    }

    fn rules(&mut self, rules: &str, depth: usize) -> Option<()> {
        let mut scanner = Scanner(rules.chars().peekable());
        loop {
            scanner.skip_space();
            let Some(c) = scanner.0.next() else { return Some(()) };
            match c {
                '[' => self.setting(&scanner.brackets()?, depth)?,
                '&' => self.reset(&mut scanner)?,
                '<' => {
                    let level = [Level::Secondary, Level::Tertiary, Level::Quaternary]
                        .into_iter()
                        .take_while(|_| scanner.accept('<'))
                        .last()
                        .unwrap_or(Level::Primary);
                    self.relation(&mut scanner, Some(level))?;
                }
                '=' => self.relation(&mut scanner, None)?,
                _ => return None,
            }
        }
    }

    fn setting(&mut self, text: &str, depth: usize) -> Option<()> {
        let (name, value) = text.split_once(' ').unwrap_or((text, ""));
        let settings = &mut self.tailoring.settings;
        match (name, value.trim()) {
            ("import", tag) => {
                let (language, kind) = tag.split_once("-u-co-").unwrap_or((tag, "standard"));
                let kind = if kind == "phonebk" { "phonebook" } else { kind };
                let i = position(&language.to_ascii_lowercase(), kind).filter(|_| depth < 8)?;
                self.rules(tailorings::RULES.get(i)?.2, depth + 1)?;
            }
            ("reorder", codes) => settings.reorder = Some(Reordering::new(codes.split(' '))?),
            ("suppressContractions", set) => {
                let set = set.strip_prefix('[')?.strip_suffix(']')?;
                for part in set.split(' ') {
                    self.tailoring.suppressed.extend(Scanner(part.chars().peekable()).characters()?);
                }
            }
            ("strength", value) => settings.strength = Some(value.parse().ok()?),
            ("alternate", "shifted") => settings.alternate = Some(Alternate::Shifted),
            ("backwards", "2") => settings.backwards = Some(true),
            ("caseLevel", "on") => settings.case_level = Some(true),
            ("caseFirst", "upper") => settings.upper_first = Some(Some(true)),
            ("caseFirst", "off") => settings.upper_first = Some(None),
            // Strings are always normalized, and Nimloth does not optimize.
            ("normalization", "on") | ("optimize", _) => {}
            _ => return None,
        }
        Some(())
    }

    /// `&`, `[before 1]` and a string or a special position.
    fn reset(&mut self, scanner: &mut Scanner<'_>) -> Option<()> {
        scanner.skip_space();
        let mut before = None;
        let mut special = None;
        if scanner.accept('[') {
            let text = scanner.brackets()?;
            match text.strip_prefix("before ") {
                Some("1") => before = Some(Level::Primary),
                Some("2") => before = Some(Level::Secondary),
                Some("3") => before = Some(Level::Tertiary),
                Some(_) => return None,
                None => special = Some(text),
            }
        }
        self.current = match special.as_deref() {
            None => {
                let text = scanner.string()?;
                if text.is_empty() {
                    return None;
                }
                self.elements(&text)
            }
            // No character of the table has only a weight of the third level.
            Some(
                "first tertiary ignorable"
                | "last tertiary ignorable"
                | "first secondary ignorable"
                | "last secondary ignorable",
            ) => Vec::new(),
            Some("first primary ignorable") => vec![self.ignorable(true)?],
            Some("last primary ignorable") => vec![self.ignorable(false)?],
            Some("last regular") => {
                let [secondary, tertiary] = COMMON;
                vec![Weights { primary: uca::weight(BEFORE_HAN), secondary, tertiary, ..Weights::default() }]
            }
            Some(_) => return None,
        };
        if let Some(level) = before {
            self.before(level)?;
        }
        Some(())
    }

    /// The first or last element of the table without a primary weight.
    fn ignorable(&self, first: bool) -> Option<Weights> {
        let elements = ducet::ELEMENTS.iter().filter(|e| **e >> 14 == 0 && **e >> 5 != 0);
        let found = if first { elements.min() } else { elements.max() };
        found.map(|e| uca::table_weights(*e, 0))
    }

    /// Removes elements that are weaker than `level`, and returns the one
    /// that the rule is about.
    fn split(&mut self, level: Level) -> Weights {
        while let Some(last) = self.current.pop() {
            if strength(&last).is_some_and(|s| s <= level) {
                return last;
            }
        }
        Weights::default()
    }

    fn weight(w: &mut Weights, level: Level) -> &mut u64 {
        match level {
            Level::Primary => &mut w.primary,
            Level::Secondary => &mut w.secondary,
            Level::Tertiary => &mut w.tertiary,
            Level::Quaternary => &mut w.quaternary,
        }
    }

    /// The list that a weight of an element is in.
    fn anchor(mut w: Weights, level: Level) -> Anchor {
        let weight = *Self::weight(&mut w, level);
        let root = weight - node(weight);
        let stronger = |l: Level, weight: u64| if l < level { weight } else { 0 };
        let parts = [
            stronger(Level::Primary, w.primary),
            stronger(Level::Secondary, w.secondary),
            stronger(Level::Tertiary, w.tertiary),
            root,
        ];
        (level, parts)
    }

    /// Makes weaker weights the common ones.
    fn reset_weaker(w: &mut Weights, level: Level) {
        if level < Level::Secondary {
            w.secondary = COMMON[0];
        }
        if level < Level::Tertiary {
            w.tertiary = COMMON[1];
        }
        if level < Level::Quaternary {
            w.quaternary = 0;
        }
    }

    /// Moves the position before everything that differs from it at `level`.
    fn before(&mut self, level: Level) -> Option<()> {
        let mut w = self.split(level);
        let weight = *Self::weight(&mut w, level);
        let node = node(weight);
        // Up to `node`, or the end of the list of the weight before.
        let root = match uca::root(weight) {
            _ if node != 0 => weight - node,
            first if level == Level::Primary && tailorings::SCRIPTS.iter().any(|s| s.0 == first) => {
                uca::weight(first - 1) | AT_START
            }
            root => uca::weight(root.checked_sub(1)?),
        };
        *Self::weight(&mut w, level) = root;
        let mut previous = 0;
        let mut at = self.first.get(&Self::anchor(w, level)).copied().unwrap_or(0);
        while at != node {
            previous = at;
            at = *self.next.get(usize::try_from(at).ok()?.checked_sub(1)?)?;
        }
        *Self::weight(&mut w, level) = root | previous;
        Self::reset_weaker(&mut w, level);
        self.current.push(w);
        Some(())
    }

    /// Puts a new weight directly after that of the current position.
    fn insert(&mut self, level: Level) -> Option<()> {
        let mut w = self.split(level);
        let weight = *Self::weight(&mut w, level);
        let new = self.next.len() as u64 + 1;
        let link = match usize::try_from(node(weight)).ok()?.checked_sub(1) {
            Some(i) => self.next.get_mut(i)?,
            None => self.first.entry(Self::anchor(w, level)).or_default(),
        };
        let following = std::mem::replace(link, new);
        self.next.push(following);
        *Self::weight(&mut w, level) = weight - node(weight) + new;
        Self::reset_weaker(&mut w, level);
        self.tailoring.quaternary |= level == Level::Quaternary;
        self.current.push(w);
        Some(())
    }

    /// What follows `<`, `<<`, `<<<`, `<<<<` (a level) or `=`.
    fn relation(&mut self, scanner: &mut Scanner<'_>, level: Option<Level>) -> Option<()> {
        if scanner.accept('*') {
            for c in scanner.characters()? {
                if let Some(level) = level {
                    self.insert(level)?;
                }
                self.map("", c.encode_utf8(&mut [0; 4]), "");
            }
            return Some(());
        }
        let mut string = scanner.string()?;
        let mut prefix = String::new();
        if scanner.accept('|') {
            prefix = std::mem::replace(&mut string, scanner.string()?);
        }
        let expansion = if scanner.accept('/') { scanner.string()? } else { String::new() };
        if string.is_empty() {
            return None;
        }
        if let Some(level) = level {
            self.insert(level)?;
        }
        self.map(&prefix, &string, &expansion);
        Some(())
    }

    /// Gives a string the elements of the position and of `expansion`.
    fn map(&mut self, prefix: &str, string: &str, expansion: &str) {
        let mut elements = self.current.clone();
        // The case is that of the characters in the table: of one for each
        // element with a primary weight, and of all others for the last.
        let table = uca::elements(string, false, None);
        let cases: Vec<u8> = table.iter().filter(|e| e.primary != 0 && !e.continued).map(|e| e.case).collect();
        let count = elements.iter().filter(|e| e.primary != 0).count();
        for (i, e) in elements.iter_mut().filter(|e| e.primary != 0).enumerate() {
            let own = if i + 1 == count { cases.get(i..) } else { cases.get(i..=i) }.unwrap_or_default();
            e.case = match own {
                [] => 0,
                [first, rest @ ..] if rest.iter().all(|c| c == first) => *first,
                _ => 1,
            };
        }
        for e in elements.iter_mut().filter(|e| e.primary == 0) {
            e.case = 0;
        }
        elements.extend(self.elements(expansion));
        let key = decompose(string);
        for n in 1..key.len() {
            self.tailoring.strings.entry(key[..n].to_vec()).or_default();
        }
        let prefix = decompose(prefix);
        let mappings = self.tailoring.strings.entry(key).or_default();
        mappings.retain(|m| m.prefix != prefix);
        let at = mappings.partition_point(|m| m.prefix.len() >= prefix.len());
        mappings.insert(at, Mapping { prefix, elements });
    }

    /// Replaces the numbers of nodes by their place after the weight of the
    /// table.
    fn finish(self) -> Tailoring {
        let mut places = vec![0u64; self.next.len() + 1];
        for first in self.first.values() {
            let (mut node, mut place) = (*first, 1);
            while let Some(i) = usize::try_from(node).ok().and_then(|n| n.checked_sub(1)) {
                places[i + 1] = place;
                place += 1;
                node = self.next[i];
            }
        }
        let mut tailoring = self.tailoring;
        let place = |weight: &mut u64| {
            let start = if uca::place(*weight) & AT_START != 0 { START } else { 0 };
            let node = usize::try_from(node(*weight)).unwrap_or(0);
            *weight = uca::weight(uca::root(*weight)) | start | places.get(node).copied().unwrap_or(0);
        };
        for e in tailoring.strings.values_mut().flatten().flat_map(|m| &mut m.elements) {
            [&mut e.primary, &mut e.secondary, &mut e.tertiary, &mut e.quaternary].into_iter().for_each(place);
            // What comes after "no weight" must be greater than the weights of
            // characters that have one at a stronger level, and less than
            // those of other such marks (UTS #10 §6, WF2).
            if e.secondary != 0 && uca::root(e.secondary) == 0 {
                e.secondary |= COMMON[0] | START;
            }
            if e.tertiary != 0 && uca::root(e.tertiary) == 0 {
                e.tertiary |= uca::weight(MAX_TERTIARY) | START;
            }
        }
        tailoring
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_rules_compile() {
        for (i, (language, kind, _)) in tailorings::RULES.iter().enumerate() {
            assert!(Order::Rules(i).tailoring().is_some(), "{language} {kind}");
        }
    }
}
