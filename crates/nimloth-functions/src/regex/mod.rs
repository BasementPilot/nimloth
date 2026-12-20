//! Regular expressions for `fn:matches`, `fn:replace`, `fn:tokenize` and
//! `fn:analyze-string` (F&O 3.1 §5.6).
//!
//! A dependency-free engine: the pattern is parsed into a tree
//! (`parse.rs`), compiled to a small instruction set (`program.rs`) and run
//! by a backtracking machine with an explicit stack (`exec.rs`), so deep
//! inputs cannot overflow the call stack.

mod charset;
mod exec;
mod parse;
mod program;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use nimloth_xdm::{Error, Result, WorkBudget};

use program::{Options, Program};

type Cache = VecDeque<(String, String, Arc<Regex>)>;

/// Recently compiled expressions.
static CACHE: Mutex<Cache> = Mutex::new(VecDeque::new());

/// A compiled regular expression.
pub(crate) struct Regex {
    program: Program,
    groups: usize,
    parents: Vec<Option<usize>>,
    case_insensitive: bool,
    memoize: bool,
    /// The sets of an expression without anything else.
    plain: Option<Vec<usize>>,
    /// Whether it matches the empty string, and the steps for finding out.
    empty: OnceLock<(bool, u64)>,
}

/// A regular expression of an XML Schema `pattern` facet, which matches
/// whole strings.
pub struct SchemaPattern(Regex);

impl std::fmt::Debug for SchemaPattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SchemaPattern").finish_non_exhaustive()
    }
}

impl SchemaPattern {
    /// Compiles a pattern (`FORX0002` if it is invalid).
    pub fn new(pattern: &str) -> Result<Self> {
        let parsed = parse::schema(pattern)?;
        let program = program::compile(&parsed.root, &Options { dot_all: false, multiline: false })?;
        let memoize = program.counters == 0;
        Ok(Self(Regex {
            program,
            groups: 0,
            parents: vec![None],
            case_insensitive: false,
            memoize,
            plain: None,
            empty: OnceLock::new(),
        }))
    }

    /// Whether the pattern matches the whole of `text`.
    pub fn matches(&self, text: &str) -> Result<bool> {
        self.matches_within(text, &WorkBudget::unlimited())
    }

    /// Like [`SchemaPattern::matches`], but takes its steps from `budget`.
    ///
    /// # Errors
    ///
    /// `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it was cancelled.
    pub fn matches_within(&self, text: &str, budget: &WorkBudget) -> Result<bool> {
        let chars: Vec<char> = text.chars().collect();
        Ok(self.0.find(&chars, 0, budget)?.is_some())
    }
}

/// Capture positions (in characters) of one match: index 0 is the whole
/// match, index `n` the `n`th group.
pub(crate) struct Captures {
    slots: Vec<Option<usize>>,
}

impl Captures {
    /// The span of group `n` (0 = the whole match), if it participated.
    pub(crate) fn group(&self, n: usize) -> Option<(usize, usize)> {
        match (self.slots.get(2 * n).copied().flatten(), self.slots.get(2 * n + 1).copied().flatten()) {
            (Some(s), Some(e)) if s <= e => Some((s, e)),
            _ => None,
        }
    }

    /// The span of the whole match.
    pub(crate) fn span(&self) -> (usize, usize) {
        self.group(0).unwrap_or((0, 0))
    }
}

/// Removes whitespace outside character class expressions (the `x` flag).
fn strip_whitespace(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut depth = 0usize;
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                out.push(c);
                // Whitespace is removed even between `\` and the escaped
                // character (outside character classes).
                let mut next = chars.next();
                while depth == 0 && matches!(next, Some(' ' | '\t' | '\n' | '\r')) {
                    next = chars.next();
                }
                if let Some(n) = next {
                    out.push(n);
                }
            }
            '[' => {
                depth += 1;
                out.push(c);
            }
            ']' if depth > 0 => {
                depth -= 1;
                out.push(c);
            }
            ' ' | '\t' | '\n' | '\r' if depth == 0 => {}
            c => out.push(c),
        }
    }
    out
}

impl Regex {
    fn compile(pattern: &str, flags: &str) -> Result<Self> {
        let (mut s, mut m, mut i, mut x, mut q) = (false, false, false, false, false);
        for f in flags.chars() {
            match f {
                's' => s = true,
                'm' => m = true,
                'i' => i = true,
                'x' => x = true,
                'q' => q = true,
                other => return Err(Error::new("FORX0001", format!("invalid regular expression flag '{other}'"))),
            }
        }
        let parsed = if q {
            parse::literal(pattern, i)
        } else if x {
            parse::parse(&strip_whitespace(pattern), i)?
        } else {
            parse::parse(pattern, i)?
        };
        let options = Options { dot_all: s, multiline: m && !q };
        let program = program::compile(&parsed.root, &options)?;
        let memoize = !parsed.has_backrefs && program.counters == 0;
        let plain = program.plain_sets();
        let (groups, parents) = (parsed.groups, parsed.parents);
        Ok(Self { program, groups, parents, case_insensitive: i, memoize, plain, empty: OnceLock::new() })
    }

    /// Compiles `pattern` with `flags`, reusing recently compiled
    /// expressions.
    pub(crate) fn new(pattern: &str, flags: &str, budget: &WorkBudget) -> Result<Arc<Self>> {
        let cached = CACHE
            .lock()
            .ok()
            .and_then(|c| c.iter().find(|(p, f, _)| p == pattern && f == flags).map(|(_, _, r)| Arc::clone(r)));
        if let Some(r) = cached {
            // As if it were compiled: the number of steps must not depend
            // on what ran before.
            budget.spend_items(r.program.insts.len())?;
            return Ok(r);
        }
        let regex = Arc::new(Self::compile(pattern, flags)?);
        budget.spend_items(regex.program.insts.len())?;
        if let Ok(mut c) = CACHE.lock() {
            if c.len() >= 32 {
                c.pop_back();
            }
            c.push_front((pattern.to_owned(), flags.to_owned(), Arc::clone(&regex)));
        }
        Ok(regex)
    }

    /// The number of capturing groups.
    pub(crate) fn groups(&self) -> usize {
        self.groups
    }

    /// The group whose parentheses directly enclose group `n`.
    pub(crate) fn parent(&self, n: usize) -> Option<usize> {
        self.parents.get(n).copied().flatten()
    }

    /// The leftmost match in `input` starting at or after `start`.
    pub(crate) fn find(&self, input: &[char], start: usize, budget: &WorkBudget) -> Result<Option<Captures>> {
        self.find_within(input, start, &mut exec::Steps::new(budget), &mut exec::Scratch::default())
    }

    fn find_within(
        &self,
        input: &[char],
        start: usize,
        steps: &mut exec::Steps<'_>,
        scratch: &mut exec::Scratch,
    ) -> Result<Option<Captures>> {
        if start > input.len() {
            return Ok(None);
        }
        let machine = exec::Machine {
            program: &self.program,
            groups: self.groups,
            case_insensitive: self.case_insensitive,
            memoize: self.memoize,
        };
        Ok(machine.search(input, start, steps, scratch)?.map(|slots| Captures { slots }))
    }

    /// Whether the expression matches the zero-length string.
    pub(crate) fn matches_empty(&self, budget: &WorkBudget) -> Result<bool> {
        if let Some((matches, steps)) = self.empty.get() {
            budget.spend(*steps)?;
            return Ok(*matches);
        }
        let before = budget.spent();
        let matches = self.find(&[], 0, budget)?.is_some();
        self.empty.get_or_init(|| (matches, budget.spent() - before));
        Ok(matches)
    }

    /// Whether [`Regex::each_plain`] can be used.
    pub(crate) fn is_plain(&self) -> bool {
        self.plain.is_some()
    }

    /// The spans in bytes of the matches of a plain expression, like [`Regex::find_all`] and with the same
    /// steps, until `found` returns `false`.
    pub(crate) fn each_plain(
        &self,
        text: &str,
        budget: &WorkBudget,
        found: &mut dyn FnMut(usize, usize) -> Result<bool>,
    ) -> Result<()> {
        /// What the machine takes besides the sets for a place that matches, one that does not, and the end.
        const MATCH: u64 = 4;
        const MISMATCH: u64 = 4;
        const END: u64 = 4;
        let Some(sets) = &self.plain else { return Ok(()) };
        let sets: Vec<_> = sets.iter().filter_map(|set| self.program.sets.get(*set)).collect();
        let mut steps = exec::Steps::new(budget);
        let mut start = 0;
        let mut taken = 0;
        steps.take_block(8)?;
        while let Some(rest) = text.get(start..).filter(|rest| !rest.is_empty()) {
            let mut chars = rest.chars();
            let matching = sets.iter().take_while(|set| chars.next().is_some_and(|c| set.contains(c))).count();
            if matching < sets.len() {
                taken += MISMATCH + matching as u64 + 1;
                start += rest.chars().next().map_or(1, char::len_utf8);
            } else {
                taken += MATCH + matching as u64;
                let end = text.len() - chars.as_str().len();
                steps.take_many(std::mem::take(&mut taken))?;
                if !found(start, end)? {
                    return Ok(());
                }
                start = end;
                steps.take_block(8)?;
            }
            if taken > 4096 {
                steps.take_many(std::mem::take(&mut taken))?;
            }
        }
        steps.take_many(taken + END)
    }

    /// All non-overlapping matches, left to right.
    pub(crate) fn find_all(&self, input: &[char], budget: &WorkBudget) -> Result<Vec<Captures>> {
        let mut out = Vec::new();
        let mut pos = 0;
        let mut steps = exec::Steps::new(budget);
        let mut scratch = exec::Scratch::default();
        while let Some(m) = self.find_within(input, pos, &mut steps, &mut scratch)? {
            let (s, e) = m.span();
            pos = if e > s { e } else { e + 1 };
            out.push(m);
            if pos > input.len() {
                break;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_match(p: &str, flags: &str, s: &str) -> bool {
        let chars: Vec<char> = s.chars().collect();
        Regex::new(p, flags, &WorkBudget::unlimited())
            .unwrap()
            .find(&chars, 0, &WorkBudget::unlimited())
            .unwrap()
            .is_some()
    }

    /// The short way finds the same as the machine, with the same steps.
    #[test]
    fn plain_expressions() {
        let texts =
            ["", "a", " ", "a b  c", "xx, yy, ,", "ä 5ö0é", "aab", "aaa", "abab", ", ", "0123456789 x0 ", "Ab aB"];
        let long = "one two, three ".repeat(400);
        for (pattern, flags) in
            [(" ", ""), ("[0-5]", ""), (", ", ""), ("ab", "i"), ("aa", ""), ("\\s", ""), ("[^a ]b", ""), (".", "q")]
        {
            let regex = Regex::compile(pattern, flags).unwrap();
            assert!(regex.is_plain(), "{pattern}");
            for text in texts.into_iter().chain([long.as_str()]) {
                let chars: Vec<char> = text.chars().collect();
                let place = |at: usize| chars.iter().take(at).map(|c| c.len_utf8()).sum::<usize>();
                let (a, b, c, d) = (
                    WorkBudget::new(1 << 40),
                    WorkBudget::new(1 << 40),
                    WorkBudget::new(1 << 40),
                    WorkBudget::new(1 << 40),
                );
                let all = regex.find_all(&chars, &a).unwrap();
                let expected: Vec<_> = all.iter().map(|m| (place(m.span().0), place(m.span().1))).collect();
                let mut found = Vec::new();
                let mut add = |s, e| {
                    found.push((s, e));
                    Ok(true)
                };
                regex.each_plain(text, &b, &mut add).unwrap();
                assert_eq!((found, b.spent()), (expected.clone(), a.spent()), "{pattern} in {text}");
                let first = regex.find(&chars, 0, &c).unwrap().is_some();
                regex.each_plain(text, &d, &mut |_, _| Ok(false)).unwrap();
                assert_eq!((first, c.spent()), (!expected.is_empty(), d.spent()), "{pattern} in {text}");
            }
            let spent = |regex: &Regex| {
                let budget = WorkBudget::new(1 << 40);
                assert!(!regex.matches_empty(&budget).unwrap());
                budget.spent()
            };
            assert_eq!(spent(&regex), spent(&regex));
        }
        for pattern in ["a|b", "a*", "(a)", "^a", "a$", ".", "a{2,3}", ""] {
            assert!(!Regex::compile(pattern, "").unwrap().is_plain(), "{pattern}");
        }
    }

    #[test]
    fn schema_patterns() {
        let m = |p: &str, s: &str| SchemaPattern::new(p).unwrap().matches(s).unwrap();
        assert!(m("a|b", "a") && !m("a|b", "ab"));
        assert!(m("^$", "^$") && !m("^$", ""));
        assert!(m("[0-9]{3}-[A-Z]*", "123-AB") && !m("[0-9]{3}", "1234"));
        assert!(m("", "") && !m("", "a"));
        assert!(m("(ab)+", "abab"));
        for bad in ["a*?", "(?:a)", "(a)\\1", "\\$", "a**", "(", "["] {
            assert!(SchemaPattern::new(bad).is_err(), "{bad}");
        }
        // Hyphens in character classes (XSD 1.1 Part 2 §G.4.1).
        assert!(m("[-a]+", "a-") && m("[a-]+", "a-") && m("[a-c-]+", "b-"));
        assert!(m("[a\\-c]+", "a-c") && !m("[a\\-c]+", "b") && m("[--[a]]", "-"));
        for bad in ["[--a]", "[+--]", "[a--]", "[a--c]"] {
            assert!(SchemaPattern::new(bad).is_err(), "{bad}");
        }
        // Block names of Unicode 3.1, and unknown ones, which match anything
        // (§G.4.2.3 and §G.4.2.4).
        assert!(m("\\p{IsGreek}", "\u{3B1}") && !m("\\p{IsGreek}", "a"));
        assert!(m("\\p{IsCombiningMarksforSymbols}", "\u{20D0}"));
        assert!(m("\\p{IsPrivateUse}", "\u{E000}") && m("\\p{IsPrivateUse}", "\u{100000}"));
        assert!(m("\\p{IsNoSuchBlock}+", "a\u{3B1}"));
        assert!(Regex::compile("\\p{IsNoSuchBlock}", "").is_err());
    }

    fn error(p: &str, flags: &str) -> String {
        match Regex::compile(p, flags) {
            Ok(_) => "ok".into(),
            Err(e) => e.code().local_name().to_owned(),
        }
    }

    #[test]
    fn basics() {
        assert!(is_match("abc", "", "xxabcxx"));
        assert!(!is_match("^abc$", "", "xxabcxx"));
        assert!(is_match("^a.c$", "", "abc"));
        assert!(!is_match("^a.c$", "", "a\nc"));
        assert!(is_match("^a.c$", "s", "a\nc"));
        assert!(is_match("^(ab)+$", "", "ababab"));
        assert!(is_match("^a{2,3}$", "", "aaa"));
        assert!(!is_match("^a{2,3}$", "", "aaaa"));
        assert!(is_match("^[a-z-[aeiou]]+$", "", "bcd"));
        assert!(!is_match("^[a-z-[aeiou]]+$", "", "bad"));
        assert!(is_match("^\\p{Lu}\\p{Ll}+$", "", "Hello"));
        assert!(is_match("^\\p{IsBasicLatin}+$", "", "abc"));
        assert!(is_match("^(a)(b)\\2\\1$", "", "abba"));
        assert!(is_match("HELLO", "i", "hello"));
        assert!(is_match("^[A-Z]+$", "i", "hello"));
        assert!(is_match("a b", "x", "ab"));
        assert!(is_match("[a b]", "x", " "));
        assert!(is_match("a.b", "q", "a.b") && !is_match("a.b", "q", "axb"));
        assert!(is_match("^b$", "m", "a\nb\nc"));
        assert!(!is_match("^b$", "", "a\nb\nc"));
        assert!(is_match("^(a*)*$", "", "aaaa"));
        assert!(!is_match("^(a*)*$", "", "aaab"));
        assert!(is_match("^(a|)+$", "", ""));
    }

    #[test]
    fn pathological_is_linear() {
        let input: String = "a".repeat(5000);
        assert!(!is_match("^(a+)+b$", "", &input));
        assert!(!is_match("^(a|aa)*c$", "", &input));
    }

    #[test]
    fn errors() {
        for p in [
            "(",
            ")",
            "[a",
            "a**",
            "*a",
            "a{2,1}",
            "\\1",
            "(a\\1)",
            "[]",
            "\\p{Foo}",
            "\\p{IsFoo}",
            "a]",
            "a}",
            "\\q",
            "[\\1]",
            "[b-a]",
            "(?a)",
        ] {
            assert_eq!(error(p, ""), "FORX0002", "{p}");
        }
        assert_eq!(error("a", "k"), "FORX0001");
        assert_eq!(error("a{,3}", ""), "FORX0002");
    }

    #[test]
    fn greedy_and_reluctant() {
        let input: Vec<char> = "aaa".chars().collect();
        let m = Regex::new("a+?", "", &WorkBudget::unlimited())
            .unwrap()
            .find(&input, 0, &WorkBudget::unlimited())
            .unwrap()
            .unwrap();
        assert_eq!(m.span(), (0, 1));
        let m = Regex::new("a+", "", &WorkBudget::unlimited())
            .unwrap()
            .find(&input, 0, &WorkBudget::unlimited())
            .unwrap()
            .unwrap();
        assert_eq!(m.span(), (0, 3));
        let all =
            Regex::new("a", "", &WorkBudget::unlimited()).unwrap().find_all(&input, &WorkBudget::unlimited()).unwrap();
        assert_eq!(all.len(), 3);
    }
}
