//! Parsing the regular expression dialect of F&O 3.1 §5.6.1: XML Schema
//! 1.1 Part 2 Appendix G regular expressions plus `^`/`$` anchors,
//! reluctant quantifiers, non-capturing groups and back-references.

use nimloth_xdm::chars::{is_name_char, is_name_start_char};
use nimloth_xdm::{Error, Result};

use super::charset::CharSet;
use crate::unicode;

/// Maximum nesting depth of groups and character class subtractions.
const MAX_NESTING: usize = 200;

/// A parsed regular expression.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Node {
    Empty,
    Set(CharSet),
    /// `.`: any character except newline and carriage return (all
    /// characters in dot-all mode).
    Dot,
    Start,
    End,
    Group(Box<Node>, Option<usize>),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
    Backref(usize),
}

impl Node {
    /// Whether the node can match the empty string.
    pub(crate) fn nullable(&self) -> bool {
        match self {
            Node::Empty | Node::Start | Node::End | Node::Backref(_) => true,
            Node::Set(_) | Node::Dot => false,
            Node::Group(n, _) => n.nullable(),
            Node::Concat(v) => v.iter().all(Node::nullable),
            Node::Alt(v) => v.iter().any(Node::nullable),
            Node::Repeat { node, min, .. } => *min == 0 || node.nullable(),
        }
    }
}

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    Error::new("FORX0002", message.into())
}

/// The result of parsing: the tree, the number of capturing groups and the
/// parent group of each group (index 0 is unused).
pub(crate) struct Parsed {
    pub(crate) root: Node,
    pub(crate) groups: usize,
    pub(crate) parents: Vec<Option<usize>>,
    pub(crate) has_backrefs: bool,
}

pub(crate) fn parse(pattern: &str, case_insensitive: bool) -> Result<Parsed> {
    parse_with(pattern, case_insensitive, false)
}

/// Parses an XML Schema regular expression (XSD 1.1 Part 2, Appendix G):
/// no anchors, reluctant quantifiers, non-capturing groups or
/// back-references. The result is anchored at both ends.
pub(crate) fn schema(pattern: &str) -> Result<Parsed> {
    let mut parsed = parse_with(pattern, false, true)?;
    let body = Node::Group(Box::new(parsed.root), None);
    parsed.root = Node::Concat(vec![Node::Start, body, Node::End]);
    Ok(parsed)
}

fn parse_with(pattern: &str, case_insensitive: bool, schema: bool) -> Result<Parsed> {
    let mut p = Parser {
        case_insensitive,
        schema,
        chars: pattern.chars().collect(),
        pos: 0,
        groups: 0,
        closed: Vec::new(),
        open: Vec::new(),
        parents: vec![None],
        has_backrefs: false,
    };
    let root = p.alternation(0)?;
    if p.pos < p.chars.len() {
        return Err(invalid(format!("unmatched ')' at position {}", p.pos + 1)));
    }
    Ok(Parsed { root, groups: p.groups, parents: p.parents, has_backrefs: p.has_backrefs })
}

/// A literal pattern (the `q` flag).
pub(crate) fn literal(pattern: &str, case_insensitive: bool) -> Parsed {
    let set = |c| if case_insensitive { CharSet::single(c).case_closure() } else { CharSet::single(c) };
    let root = Node::Concat(pattern.chars().map(|c| Node::Set(set(c))).collect());
    Parsed { root, groups: 0, parents: vec![None], has_backrefs: false }
}

struct Parser {
    case_insensitive: bool,
    /// XML Schema syntax instead of the F&O extensions.
    schema: bool,
    chars: Vec<char>,
    pos: usize,
    groups: usize,
    closed: Vec<bool>,
    open: Vec<usize>,
    parents: Vec<Option<usize>>,
    has_backrefs: bool,
}

impl Parser {
    /// A set of characters written literally (single characters and
    /// ranges), closed under case mapping in case-insensitive mode.
    fn literal_set(&self, set: CharSet) -> CharSet {
        if self.case_insensitive { set.case_closure() } else { set }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn alternation(&mut self, depth: usize) -> Result<Node> {
        if depth > MAX_NESTING {
            return Err(Error::dynamic_limit_of(
                nimloth_xdm::LimitKind::Depth,
                "regular expression nesting is too deep",
            ));
        }
        let mut branches = vec![self.branch(depth)?];
        while self.peek() == Some('|') {
            self.pos += 1;
            branches.push(self.branch(depth)?);
        }
        Ok(if branches.len() == 1 { branches.pop().unwrap_or(Node::Empty) } else { Node::Alt(branches) })
    }

    fn branch(&mut self, depth: usize) -> Result<Node> {
        let mut pieces = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom(depth)?;
            pieces.push(self.quantified(atom)?);
        }
        Ok(match pieces.len() {
            0 => Node::Empty,
            1 => pieces.pop().unwrap_or(Node::Empty),
            _ => Node::Concat(pieces),
        })
    }

    fn quantified(&mut self, atom: Node) -> Result<Node> {
        let (min, max) = match self.peek() {
            Some('?') => (0, Some(1)),
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('{') => {
                self.pos += 1;
                let quantifier = self.quantity()?;
                self.pos -= 1;
                quantifier
            }
            _ => return Ok(atom),
        };
        self.pos += 1;
        let greedy = if !self.schema && self.peek() == Some('?') {
            self.pos += 1;
            false
        } else {
            true
        };
        if matches!(self.peek(), Some('?' | '*' | '+' | '{')) {
            return Err(invalid("a quantifier cannot follow a quantifier"));
        }
        Ok(Node::Repeat { node: Box::new(atom), min, max, greedy })
    }

    /// `n}`, `n,}` or `n,m}` after `{`; leaves `pos` after the `}`.
    fn quantity(&mut self) -> Result<(u32, Option<u32>)> {
        let min = self.number()?.ok_or_else(|| invalid("a quantifier needs a minimum"))?;
        let max = if self.peek() == Some(',') {
            self.pos += 1;
            self.number()?
        } else {
            Some(min)
        };
        if self.peek() != Some('}') {
            return Err(invalid("malformed quantifier"));
        }
        self.pos += 1;
        if max.is_some_and(|m| m < min) {
            return Err(invalid("quantifier maximum is less than its minimum"));
        }
        Ok((min, max))
    }

    fn number(&mut self) -> Result<Option<u32>> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if start == self.pos {
            return Ok(None);
        }
        let digits: String = self.chars[start..self.pos].iter().collect();
        // Bounds beyond u32 behave like u32::MAX (they cannot be reached).
        Ok(Some(digits.parse::<u32>().unwrap_or(u32::MAX)))
    }

    fn atom(&mut self, depth: usize) -> Result<Node> {
        let Some(c) = self.peek() else {
            return Ok(Node::Empty);
        };
        self.pos += 1;
        match c {
            '(' => {
                let capture = if self.schema && self.peek() != Some('?') {
                    None
                } else if self.peek() == Some('?') {
                    if self.schema {
                        return Err(invalid("'(?' is not allowed in a schema pattern"));
                    }
                    if self.peek_at(1) != Some(':') {
                        return Err(invalid("'(?' must be followed by ':'"));
                    }
                    self.pos += 2;
                    None
                } else {
                    self.groups += 1;
                    self.closed.push(false);
                    self.parents.push(self.open.last().copied());
                    self.open.push(self.groups);
                    Some(self.groups)
                };
                let inner = self.alternation(depth + 1)?;
                if self.peek() != Some(')') {
                    return Err(invalid("missing ')'"));
                }
                self.pos += 1;
                if let Some(g) = capture {
                    self.open.pop();
                    if let Some(c) = self.closed.get_mut(g - 1) {
                        *c = true;
                    }
                }
                Ok(Node::Group(Box::new(inner), capture))
            }
            '[' => Ok(Node::Set(self.class_expr(depth + 1)?)),
            '.' => Ok(Node::Dot),
            '^' if !self.schema => Ok(Node::Start),
            '$' if !self.schema => Ok(Node::End),
            '\\' => self.escape_atom(),
            '?' | '*' | '+' | '{' => Err(invalid(format!("quantifier '{c}' without a preceding atom"))),
            ')' | ']' | '}' => Err(invalid(format!("unescaped '{c}'"))),
            c => Ok(Node::Set(self.literal_set(CharSet::single(c)))),
        }
    }

    fn escape_atom(&mut self) -> Result<Node> {
        match self.peek() {
            Some(d @ '1'..='9') if !self.schema => {
                self.pos += 1;
                let mut n = d.to_digit(10).map_or(0, |d| d as usize);
                // Further digits belong to the reference while the group
                // they would name has already been opened.
                while let Some(next) = self.peek().and_then(|c| c.to_digit(10)) {
                    let candidate = n * 10 + next as usize;
                    if candidate > self.groups {
                        break;
                    }
                    n = candidate;
                    self.pos += 1;
                }
                if n > self.groups || !self.closed.get(n - 1).copied().unwrap_or(false) {
                    return Err(invalid(format!("back-reference \\{n} to a group that is not closed before it")));
                }
                self.has_backrefs = true;
                Ok(Node::Backref(n))
            }
            Some(
                'n' | 'r' | 't' | '\\' | '|' | '.' | '?' | '*' | '+' | '(' | ')' | '{' | '}' | '-' | '[' | ']' | '^'
                | '$',
            ) => {
                let set = self.escape()?;
                Ok(Node::Set(self.literal_set(set)))
            }
            _ => Ok(Node::Set(self.escape()?)),
        }
    }

    /// An escape after `\` (other than a back-reference).
    fn escape(&mut self) -> Result<CharSet> {
        let c = self.peek().ok_or_else(|| invalid("'\\' at the end of the expression"))?;
        self.pos += 1;
        if c == '$' && self.schema {
            return Err(invalid("invalid escape '\\$'"));
        }
        Ok(match c {
            'n' => CharSet::single('\n'),
            'r' => CharSet::single('\r'),
            't' => CharSet::single('\t'),
            '\\' | '|' | '.' | '?' | '*' | '+' | '(' | ')' | '{' | '}' | '-' | '[' | ']' | '^' | '$' => {
                CharSet::single(c)
            }
            's' => whitespace(),
            'S' => whitespace().complement(),
            'i' => name_start(),
            'I' => name_start().complement(),
            'c' => name_chars(),
            'C' => name_chars().complement(),
            'd' => category("Nd"),
            'D' => category("Nd").complement(),
            'w' => word(),
            'W' => word().complement(),
            'p' | 'P' => {
                let set = self.property()?;
                if c == 'P' { set.complement() } else { set }
            }
            other => return Err(invalid(format!("invalid escape '\\{other}'"))),
        })
    }

    /// `{name}` after `\p` or `\P`.
    fn property(&mut self) -> Result<CharSet> {
        if self.peek() != Some('{') {
            return Err(invalid("'\\p' must be followed by '{'"));
        }
        self.pos += 1;
        let start = self.pos;
        while self.peek().is_some_and(|c| c != '}') {
            self.pos += 1;
        }
        if self.peek() != Some('}') {
            return Err(invalid("unterminated '\\p{'"));
        }
        let name: String = self.chars[start..self.pos].iter().collect();
        self.pos += 1;
        if let Some(block) = name.strip_prefix("Is") {
            if block.is_empty() || !block.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                return Err(invalid(format!("invalid block name '{name}'")));
            }
            // Names of Unicode 3.1 that later versions changed
            // (XSD 1.1 Part 2 §G.4.2.3).
            match block {
                "Greek" => return Ok(CharSet::from_ranges(vec![(0x370, 0x3FF)])),
                "CombiningMarksforSymbols" => return Ok(CharSet::from_ranges(vec![(0x20D0, 0x20FF)])),
                "PrivateUse" => {
                    let ranges = vec![(0xE000, 0xF8FF), (0xF0000, 0xFFFFD), (0x100000, 0x10FFFD)];
                    return Ok(CharSet::from_ranges(ranges));
                }
                // In schemas an unknown block matches anything (§G.4.2.4).
                _ if self.schema && unicode::block_range(block).is_none() => {
                    return Ok(CharSet::empty().complement());
                }
                _ => {}
            }
            let (a, b) = unicode::block_range(block).ok_or_else(|| invalid(format!("unknown block '{block}'")))?;
            return Ok(CharSet::from_ranges(vec![(a, b)]));
        }
        if unicode::is_category_name(&name) {
            Ok(category(&name))
        } else {
            Err(invalid(format!("unknown character category '{name}'")))
        }
    }

    /// A character class expression after `[`, up to and including `]`.
    fn class_expr(&mut self, depth: usize) -> Result<CharSet> {
        if depth > MAX_NESTING {
            return Err(Error::dynamic_limit_of(nimloth_xdm::LimitKind::Depth, "character class nesting is too deep"));
        }
        let negated = if self.peek() == Some('^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut set = CharSet::empty();
        let mut parts = 0usize;
        loop {
            let c = self.peek().ok_or_else(|| invalid("missing ']'"))?;
            match c {
                ']' => {
                    if parts == 0 {
                        return Err(invalid("empty character class"));
                    }
                    self.pos += 1;
                    break;
                }
                '-' if self.peek_at(1) == Some('[') && parts > 0 => {
                    self.pos += 2;
                    let subtracted = self.class_expr(depth + 1)?;
                    if self.peek() != Some(']') {
                        return Err(invalid("a subtraction must end the character class"));
                    }
                    self.pos += 1;
                    let positive = if negated { set.complement() } else { set };
                    return Ok(positive.subtract(&subtracted));
                }
                '[' => return Err(invalid("unescaped '[' in a character class")),
                _ => {}
            }
            parts += 1;
            let start_is_hyphen = c == '-';
            match self.class_atom()? {
                ClassAtom::Set(s) => set = set.union(&s),
                ClassAtom::Char(first) => {
                    // A range `a-z`; a hyphen before `]`, `[` or `-[` is
                    // not part of one. Neither end can be an unescaped
                    // hyphen (XSD 1.1 Part 2 §G.4.1).
                    let is_range = self.peek() == Some('-')
                        && !matches!(self.peek_at(1), Some(']' | '[') | None)
                        && !(self.peek_at(1) == Some('-') && self.peek_at(2) == Some('['));
                    if is_range {
                        self.pos += 1;
                        if start_is_hyphen || self.peek() == Some('-') {
                            return Err(invalid("an unescaped hyphen cannot start or end a range"));
                        }
                        let last = match self.class_atom()? {
                            ClassAtom::Char(c) => c,
                            ClassAtom::Set(_) => {
                                return Err(invalid("a range cannot end with a multi-character escape"));
                            }
                        };
                        if last < first {
                            return Err(invalid(format!("invalid range '{first}-{last}'")));
                        }
                        set = set.union(&self.literal_set(CharSet::range(first, last)));
                    } else {
                        set = set.union(&self.literal_set(CharSet::single(first)));
                    }
                }
            }
        }
        Ok(if negated { set.complement() } else { set })
    }

    fn class_atom(&mut self) -> Result<ClassAtom> {
        let c = self.peek().ok_or_else(|| invalid("missing ']'"))?;
        self.pos += 1;
        match c {
            '\\' => {
                let escaped = self.peek();
                if escaped.is_some_and(|c| c.is_ascii_digit()) {
                    return Err(invalid("back-references are not allowed in a character class"));
                }
                let set = self.escape()?;
                // Single-character escapes can be range endpoints.
                let single_escape = matches!(
                    escaped,
                    Some(
                        'n' | 'r'
                            | 't'
                            | '\\'
                            | '|'
                            | '.'
                            | '?'
                            | '*'
                            | '+'
                            | '('
                            | ')'
                            | '{'
                            | '}'
                            | '-'
                            | '['
                            | ']'
                            | '^'
                            | '$'
                    )
                );
                if single_escape {
                    if let Some(single) = single_char(&set) {
                        return Ok(ClassAtom::Char(single));
                    }
                }
                Ok(ClassAtom::Set(set))
            }
            '[' | ']' => Err(invalid(format!("unescaped '{c}' in a character class"))),
            c => Ok(ClassAtom::Char(c)),
        }
    }
}

enum ClassAtom {
    Char(char),
    Set(CharSet),
}

fn single_char(set: &CharSet) -> Option<char> {
    let ranges = set.ranges();
    match ranges {
        [(a, b)] if a == b => char::from_u32(*a),
        _ => None,
    }
}

fn whitespace() -> CharSet {
    CharSet::from_ranges(vec![(0x9, 0xA), (0xD, 0xD), (0x20, 0x20)])
}

fn category(name: &str) -> CharSet {
    CharSet::from_ranges(unicode::category_ranges(name))
}

/// `\w`: all characters except punctuation, separators and "other".
fn word() -> CharSet {
    category("P").union(&category("Z")).union(&category("C")).complement()
}

fn ranges_of(predicate: fn(char) -> bool) -> CharSet {
    let mut ranges = Vec::new();
    let mut start: Option<u32> = None;
    for cp in 0..=0x11_0000u32 {
        let inside = char::from_u32(cp).is_some_and(predicate);
        match (inside, start) {
            (true, None) => start = Some(cp),
            (false, Some(s)) => {
                ranges.push((s, cp - 1));
                start = None;
            }
            _ => {}
        }
    }
    CharSet::from_ranges(ranges)
}

fn name_start() -> CharSet {
    static SET: std::sync::OnceLock<CharSet> = std::sync::OnceLock::new();
    SET.get_or_init(|| ranges_of(is_name_start_char)).clone()
}

fn name_chars() -> CharSet {
    static SET: std::sync::OnceLock<CharSet> = std::sync::OnceLock::new();
    SET.get_or_init(|| ranges_of(is_name_char)).clone()
}
