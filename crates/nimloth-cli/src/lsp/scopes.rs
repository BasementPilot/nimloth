//! Where the variables are known that expressions bind themselves, with `let`, `for`, parameters and the like. The text is
//! often not complete, so this goes through its words and does not need a parser.

use std::ops::{Range, RangeInclusive};

use nimloth::editor::is_name_char;

use super::text::name_length;

/// What a text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// An expression in an attribute.
    Expression,
    /// Text with expressions in braces.
    Template,
    /// A query, whose elements can have expressions in braces.
    Query,
}

/// A variable that an expression binds.
#[derive(Debug)]
struct Binding {
    /// Where its name is, without `$`.
    name: Range<usize>,
    /// Where it is known. The start is missing before that.
    start: Option<usize>,
    end: usize,
}

/// The variables of a text.
#[derive(Debug, Default)]
pub(crate) struct Variables {
    bindings: Vec<Binding>,
    /// What is no expression: comments, markup and its text.
    others: Vec<Range<usize>>,
    /// The offsets in them and in strings, with the last ones.
    texts: Vec<RangeInclusive<usize>>,
    /// Whether an element, comment or the like does not end.
    is_open: bool,
    /// The names after `$`, which are not in strings, comments or the text of elements.
    names: Vec<Range<usize>>,
}

impl Variables {
    pub fn new(text: &str, form: Form) -> Self {
        let mut walk = Walk {
            text,
            form,
            pos: 0,
            open: Vec::new(),
            braces: 0,
            found: Self::default(),
            params: Vec::new(),
            is_operand: false,
            is_type: false,
            is_other: false,
            last: "",
        };
        if form == Form::Template {
            walk.open.push(Open::Text);
        }
        while walk.pos < text.len() {
            let before = walk.pos;
            let is_markup = walk.is_markup();
            walk.is_other = is_markup;
            walk.step();
            // Every step goes on.
            walk.pos = walk.pos.max(before + 1);
            while !text.is_char_boundary(walk.pos) {
                walk.pos += 1;
            }
            if walk.is_other {
                // The brace that ends the text belongs to the expression.
                let brace = usize::from(is_markup && matches!(walk.open.last(), Some(Open::Group { .. })));
                let end = walk.pos.max(before + brace) - brace;
                let goes_on = brace > 0 || walk.is_markup() || walk.found.is_open;
                walk.found.others.push(before..end);
                walk.found.texts.push(before + usize::from(!is_markup)..=end - usize::from(!goes_on));
            }
        }
        walk.pos = text.len();
        walk.found.is_open |= walk.is_markup();
        while let Some(open) = walk.open.pop() {
            walk.close(open);
        }
        walk.found
    }

    /// The name at an offset, if a variable is there.
    pub fn name_at(&self, offset: usize) -> Option<Range<usize>> {
        self.names.iter().find(|name| name.start <= offset && offset <= name.end).cloned()
    }

    /// Whether an expression can be at an offset, and not the text of a string, comment or element.
    pub fn is_code(&self, offset: usize) -> bool {
        !self.texts.iter().any(|text| text.contains(&offset))
    }

    /// Where the variable at an offset is bound: at the innermost place with its name.
    pub fn binding(&self, text: &str, offset: usize) -> Option<Range<usize>> {
        let name = self.name_at(offset)?;
        if let Some(own) = self.bindings.iter().find(|binding| binding.name == name) {
            return Some(own.name.clone());
        }
        let is_same = |binding: &&Binding| text.get(binding.name.clone()) == text.get(name.clone());
        let mut known = self.bindings.iter().rev().filter(|binding| binding.is_known(name.start));
        known.find(is_same).map(|binding| binding.name.clone())
    }

    /// The names of those that are known at an offset, the innermost first.
    pub fn known(&self, offset: usize) -> impl Iterator<Item = Range<usize>> + '_ {
        self.bindings.iter().rev().filter(move |binding| binding.is_known(offset)).map(|binding| binding.name.clone())
    }
}

impl Binding {
    fn is_known(&self, offset: usize) -> bool {
        self.start.is_some_and(|start| start <= offset) && offset <= self.end
    }
}

/// What has begun and not ended.
#[derive(Debug)]
enum Open {
    /// Parentheses, brackets or braces. The variables are parameters: those of a function if this is its body, and
    /// those that it declares if `is_list`.
    Group {
        end: char,
        bound: Vec<usize>,
        is_list: bool,
        is_type: bool,
    },
    /// `for`, `let`, `some`, `every` or `case`, up to the end of what comes after `return` or `satisfies`.
    Clause {
        bound: Vec<usize>,
        has_result: bool,
    },
    If {
        has_else: bool,
    },
    /// `typeswitch`, or `switch`, whose cases bind nothing.
    Switch {
        is_type: bool,
    },
    /// The start tag of an element, a value in it, and the content.
    Tag,
    Value(char),
    Content,
    /// Text around expressions in braces.
    Text,
    /// A string constructor of a query, whose expressions are between `` `{ `` and `` }` ``.
    Constructor,
}

struct Walk<'a> {
    text: &'a str,
    form: Form,
    pos: usize,
    open: Vec<Open>,
    /// How many groups end with a brace.
    braces: usize,
    found: Variables,
    /// The parameters of a function whose body has not begun.
    params: Vec<usize>,
    /// Whether the last word can end an expression.
    is_operand: bool,
    /// Whether it belongs to a type, after which `*` and `+` are no operators.
    is_type: bool,
    /// Whether this step goes through something else than an expression.
    is_other: bool,
    last: &'a str,
}

impl<'a> Walk<'a> {
    fn rest(&self) -> &'a str {
        self.text.get(self.pos..).unwrap_or_default()
    }

    /// Whether this is text of an element or the like.
    fn is_markup(&self) -> bool {
        let open = self.open.last();
        matches!(open, Some(Open::Tag | Open::Value(_) | Open::Content | Open::Text | Open::Constructor))
    }

    fn step(&mut self) {
        match self.open.last() {
            Some(Open::Tag) => self.tag(),
            Some(Open::Value(_) | Open::Content | Open::Text) => self.characters(),
            Some(Open::Constructor) => self.constructor(),
            _ => self.word(),
        }
    }

    /// Goes on to what comes after the next `end`, or to the end of the text.
    fn skip(&mut self, start: usize, end: &str) {
        let rest = self.rest().get(start..).unwrap_or_default();
        let found = rest.find(end);
        self.found.is_open |= found.is_none();
        self.pos += start + found.map_or(rest.len(), |i| i + end.len());
    }

    fn tag(&mut self) {
        let rest = self.rest();
        let Some(at) = rest.find(['>', '"', '\'']) else {
            self.pos = self.text.len();
            return;
        };
        self.pos += at + 1;
        match rest.as_bytes().get(at) {
            Some(b'>') => {
                self.open.pop();
                if rest.get(..at).is_some_and(|tag| tag.ends_with('/')) {
                    self.is_operand = true;
                } else {
                    self.open.push(Open::Content);
                }
            }
            quote => self.open.push(Open::Value(if quote == Some(&b'"') { '"' } else { '\'' })),
        }
    }

    /// Text in which expressions are in braces.
    fn characters(&mut self) {
        let end = match self.open.last() {
            Some(Open::Value(quote)) => *quote,
            Some(Open::Content) => '<',
            _ => '{',
        };
        let Some(at) = self.rest().find([end, '{', '}']) else {
            self.pos = self.text.len();
            return;
        };
        self.pos += at;
        let mut rest = self.rest().chars();
        let (first, second) = (rest.next(), rest.next());
        if first == second && first != Some('<') {
            // Two of them stand for one that belongs to the text.
            self.pos += 2;
        } else if first == Some('{') {
            self.begin('{');
        } else if first != Some(end) {
            self.pos += 1;
        } else if end != '<' {
            self.pos += 1;
            self.open.pop();
        } else if second == Some('/') {
            self.skip(0, ">");
            self.open.pop();
            self.is_operand = true;
        } else {
            self.markup();
        }
    }

    /// The text of a string constructor.
    fn constructor(&mut self) {
        let rest = self.rest();
        // Both at once: the end is far away in a long one.
        let begins = |at: &usize, mark: &str| rest.get(*at..).is_some_and(|rest| rest.starts_with(mark));
        let mut places = rest.match_indices(['`', ']']).map(|(at, _)| at);
        let mark = places.find(|at| begins(at, "`{") || begins(at, "]``"));
        if let Some(expression) = mark.filter(|at| begins(at, "`{")) {
            self.pos += expression + 1;
            self.begin('{');
        } else {
            self.skip(0, "]``");
            self.open.pop();
            self.after(true, "'");
        }
    }

    /// An element, comment or the like that begins here.
    fn markup(&mut self) {
        self.is_other = true;
        let rest = self.rest();
        for (start, end) in [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")] {
            if rest.starts_with(start) {
                self.skip(start.len(), end);
                self.is_operand = true;
                return;
            }
        }
        self.pos += 1 + rest.get(1..).map_or(0, name_length);
        self.open.push(Open::Tag);
    }

    fn begin(&mut self, start: char) {
        self.pos += 1;
        let end = match start {
            '(' => ')',
            '[' => ']',
            _ => '}',
        };
        // The parameters of a function that is a type have no names.
        let is_type =
            self.is_type || matches!(self.open.last(), Some(Open::Group { end: ')' | ']', is_type: true, .. }));
        let is_list = start == '(' && self.last == "function" && !is_type;
        let mut bound = Vec::new();
        if start == '{' {
            self.braces += 1;
            bound = std::mem::take(&mut self.params);
            self.know(&bound);
        }
        self.open.push(Open::Group { end, bound, is_list, is_type });
        self.after(false, "(");
    }

    fn end(&mut self, end: char) {
        let nearest = self.open.iter().rev().find_map(|open| match open {
            Open::Group { end, .. } => Some(*end),
            _ => None,
        });
        // Braces also end what is not complete in them.
        if nearest == Some(end) || end == '}' && self.braces > 0 {
            while let Some(open) = self.open.pop() {
                let found = match &open {
                    Open::Group { end: own, is_type, .. } if *own == end => Some(*is_type),
                    _ => None,
                };
                self.close(open);
                if let Some(is_type) = found {
                    self.is_type = is_type;
                    break;
                }
            }
        }
        self.pos += 1;
        self.is_operand = true;
        self.last = ")";
        if matches!(self.open.last(), Some(Open::Constructor)) && self.rest().starts_with('`') {
            self.pos += 1;
        }
    }

    fn close(&mut self, open: Open) {
        match open {
            Open::Group { bound, is_list: true, .. } => self.params = bound,
            Open::Group { end, bound, .. } => {
                self.braces -= usize::from(end == '}');
                self.forget(&bound);
            }
            Open::Clause { bound, .. } => self.forget(&bound),
            _ => {}
        }
    }

    fn know(&mut self, bound: &[usize]) {
        for index in bound.iter().rev() {
            match self.found.bindings.get_mut(*index) {
                Some(binding) if binding.start.is_none() => binding.start = Some(self.pos),
                // Those before are known already.
                _ => break,
            }
        }
    }

    fn forget(&mut self, bound: &[usize]) {
        for index in bound {
            if let Some(binding) = self.found.bindings.get_mut(*index) {
                binding.end = self.pos;
            }
        }
    }

    /// Ends what is in the same group until something is open that `is_it` describes.
    fn unwind(&mut self, is_it: impl Fn(&Open) -> bool) -> bool {
        while let Some(open) = self.open.last() {
            if is_it(open) {
                return true;
            }
            if !matches!(open, Open::Clause { .. } | Open::If { .. } | Open::Switch { .. }) {
                break;
            }
            if let Some(open) = self.open.pop() {
                self.close(open);
            }
        }
        false
    }

    /// Ends what is complete, so that a clause without its result is the last. Its variables are known from here on.
    fn next_part(&mut self) -> bool {
        let found = self.unwind(|open| matches!(open, Open::Clause { has_result: false, .. }));
        let bound = match self.open.last_mut() {
            Some(Open::Clause { bound, .. }) if found => std::mem::take(bound),
            _ => return false,
        };
        self.know(&bound);
        if let Some(Open::Clause { bound: place, .. }) = self.open.last_mut() {
            *place = bound;
        }
        true
    }

    fn after(&mut self, is_operand: bool, word: &'a str) {
        self.is_operand = is_operand;
        self.is_type = false;
        self.last = word;
    }

    /// A word or another sign of an expression.
    fn word(&mut self) {
        let rest = self.rest();
        let trimmed = self.without_only_space(rest);
        if trimmed.len() < rest.len() {
            self.pos += rest.len() - trimmed.len();
            return;
        }
        let Some(first) = rest.chars().next() else { return };
        match first {
            '(' if rest.starts_with("(:") => {
                self.is_other = true;
                let length = comment_length(rest);
                self.found.is_open = length.is_none();
                self.pos += length.unwrap_or(rest.len());
            }
            '(' | '[' | '{' => self.begin(first),
            ')' | ']' | '}' => self.end(first),
            '"' | '\'' => self.string(first, 1),
            '&' if self.form != Form::Query => match self.reference(rest) {
                Some((quote @ ('"' | '\''), length)) => self.string(quote, length),
                found => {
                    self.pos += found.map_or(1, |(_, length)| length);
                    self.after(false, "<");
                }
            },
            '`' if self.form == Form::Query && rest.starts_with("``[") => {
                self.is_other = true;
                self.pos += 3;
                self.open.push(Open::Constructor);
            }
            '$' => self.variable(),
            '<' if self.form == Form::Query && !self.is_operand && self.begins_markup() => self.markup(),
            ',' => {
                self.next_part();
                self.pos += 1;
                self.after(false, ",");
            }
            ';' => {
                self.unwind(|_| false);
                self.params.clear();
                self.pos += 1;
                self.after(false, ";");
            }
            _ if is_name_char(first) && first != ':' => self.name(),
            '*' | '+' | '?' if self.is_type && self.is_operand => {
                self.pos += 1;
                self.after(true, "*");
            }
            _ => {
                self.pos += first.len_utf8();
                // `*` is a name where no operator can be.
                let is_operand = first == '*' && !self.is_operand;
                self.after(is_operand, "+");
            }
        }
    }

    fn begins_markup(&self) -> bool {
        let next = self.rest().get(1..).and_then(|rest| rest.chars().next());
        next.is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | '!' | '?'))
    }

    /// The character that a reference stands for with which a text begins, and how long it is. In a query, there are only
    /// some in strings.
    fn reference(&self, text: &str) -> Option<(char, usize)> {
        let name = text.strip_prefix('&').filter(|_| self.form != Form::Query)?;
        let end = name.find(|c: char| !c.is_alphanumeric() && c != '#').filter(|i| name[*i..].starts_with(';'))?;
        let found = match (&name[..end], name[..end].strip_prefix('#')) {
            (_, Some(number)) => {
                let code = match number.strip_prefix('x') {
                    Some(digits) => u32::from_str_radix(digits, 16),
                    None => number.parse(),
                };
                code.ok().and_then(char::from_u32).unwrap_or('?')
            }
            ("quot", _) => '"',
            ("apos", _) => '\'',
            _ => '?',
        };
        Some((found, end + 2))
    }

    /// A string between two of the same quotation marks, of which the first is so long.
    fn string(&mut self, quote: char, length: usize) {
        let start = self.pos;
        self.pos += length;
        let inner = self.rest();
        let mut from = 0;
        while let Some(at) = inner.get(from..).and_then(|rest| rest.find([quote, '&'])) {
            let rest = inner.get(from + at..).unwrap_or_default();
            let (found, length) =
                self.reference(rest).unwrap_or((if rest.starts_with(quote) { quote } else { '&' }, 1));
            from += at + length;
            if found == quote {
                self.pos += from;
                self.found.texts.push(start + 1..=self.pos - 1);
                break;
            }
        }
        self.after(true, "'");
    }

    /// How long the name is that begins here, with `Q{uri}` in front of it.
    fn name_length(&self) -> usize {
        let rest = self.rest();
        let braced = rest.strip_prefix("Q{").and_then(|rest| {
            let end = rest.find(['{', '}'])?;
            rest.get(end..)?.starts_with('}').then_some(end + 3)
        });
        let braced = braced.unwrap_or(0);
        let local = rest.get(braced..).unwrap_or_default();
        let end = local.find(|c| !is_name_char(c)).unwrap_or(local.len());
        // A colon at the end belongs to `:=`.
        braced + local.get(..end).unwrap_or_default().trim_end_matches(':').len()
    }

    /// What comes after white space and comments.
    fn next(&self) -> &'a str {
        self.without_space(self.rest())
    }

    fn without_space(&self, text: &'a str) -> &'a str {
        let mut rest = self.without_only_space(text);
        while rest.starts_with("(:") {
            let length = comment_length(rest).unwrap_or(rest.len());
            rest = self.without_only_space(rest.get(length..).unwrap_or_default());
        }
        rest
    }

    fn without_only_space(&self, text: &'a str) -> &'a str {
        let mut rest = text.trim_start();
        while let Some((' ' | '\t' | '\n' | '\r', length)) = self.reference(rest) {
            rest = rest.get(length..).unwrap_or_default().trim_start();
        }
        rest
    }

    fn next_is(&self, words: &[&str]) -> bool {
        let next = self.next();
        words.iter().any(|word| next.strip_prefix(word).is_some_and(|rest| !rest.starts_with(is_name_char)))
    }

    fn variable(&mut self) {
        self.pos += 1;
        let name = self.pos..self.pos + self.name_length();
        self.pos = name.end;
        let binds = self.next().starts_with(":=") || self.next_is(&["in", "as", "at", "allowing"]);
        let index = self.found.bindings.len();
        let is_bound = match (self.open.last_mut(), self.last) {
            (Some(Open::Group { bound, is_list: true, .. }), "(" | ",") => Some(bound),
            (Some(Open::Clause { bound, has_result: false }), "for" | "at") => Some(bound),
            (Some(Open::Clause { bound, has_result: false }), "," | "by") if binds => Some(bound),
            _ => None,
        };
        if let Some(bound) = is_bound.filter(|_| !name.is_empty()) {
            bound.push(index);
            self.found.bindings.push(Binding { name: name.clone(), start: None, end: self.text.len() });
        }
        self.found.names.push(name);
        self.after(true, "$");
    }

    fn name(&mut self) {
        let length = self.name_length().max(1);
        let name = self.rest().get(..length).unwrap_or_default();
        let start = self.pos;
        self.pos += length;
        if self.last == "function" {
            // The name of one that a query declares.
            self.is_operand = true;
            return;
        }
        if name == "-" {
            self.after(false, "-");
            return;
        }
        let is_before_variable = self.next().starts_with('$');
        if !self.is_operand {
            match name {
                "for" | "let" | "some" | "every" if is_before_variable || self.next_is(&["tumbling", "sliding"]) => {
                    self.open.push(Open::Clause { bound: Vec::new(), has_result: false });
                    self.after(false, "for");
                }
                "if" if self.next().starts_with('(') => {
                    self.open.push(Open::If { has_else: false });
                    self.after(false, name);
                }
                "switch" | "typeswitch" if self.next().starts_with('(') => {
                    self.open.push(Open::Switch { is_type: name == "typeswitch" });
                    self.after(false, name);
                }
                _ => {
                    self.is_operand = true;
                    self.last = name;
                }
            }
            return;
        }
        // The part before ends before the word.
        let end = std::mem::replace(&mut self.pos, start);
        let mut last = name;
        let is_operand = match name {
            "for" | "let" if is_before_variable || self.word_after(end, &["tumbling", "sliding"]) => {
                if !self.next_part() {
                    self.open.push(Open::Clause { bound: Vec::new(), has_result: false });
                }
                last = "for";
                false
            }
            "return" | "satisfies" => {
                if self.next_part() {
                    if let Some(Open::Clause { has_result, .. }) = self.open.last_mut() {
                        *has_result = true;
                    }
                }
                false
            }
            "where" | "group" | "order" | "stable" | "when" => {
                self.next_part();
                name == "stable" || name == "group" || name == "order"
            }
            "count" | "start" | "end" if is_before_variable => {
                self.next_part();
                last = "for";
                false
            }
            "at" | "previous" | "next" if is_before_variable => {
                last = "at";
                false
            }
            "window" if is_before_variable => {
                last = "for";
                false
            }
            "else" => {
                if self.unwind(|open| matches!(open, Open::If { has_else: false })) {
                    if let Some(Open::If { has_else }) = self.open.last_mut() {
                        *has_else = true;
                    }
                }
                false
            }
            "case" | "default" => {
                self.unwind(|open| matches!(open, Open::Switch { .. }));
                let is_type = matches!(self.open.last(), Some(Open::Switch { is_type: true }));
                self.open.push(Open::Clause { bound: Vec::new(), has_result: false });
                last = match (name, is_type) {
                    ("default", true) => "for",
                    (_, true) => "by",
                    _ => name,
                };
                // The `return` after it is no name.
                name == "default" && !is_before_variable
            }
            "then" | "and" | "or" | "div" | "idiv" | "mod" | "union" | "intersect" | "except" | "to" | "eq" | "ne"
            | "lt" | "gt" | "le" | "ge" | "is" | "in" | "by" | "as" | "of" => false,
            _ => true,
        };
        self.pos = end;
        self.after(is_operand, last);
        self.is_type = matches!(name, "as" | "of");
    }

    fn word_after(&self, start: usize, words: &[&str]) -> bool {
        let next = self.without_space(self.text.get(start..).unwrap_or_default());
        words.iter().any(|word| next.starts_with(word))
    }
}

/// The length of the comment that a text begins with, and of those in it. `None` if it does not end.
fn comment_length(text: &str) -> Option<usize> {
    let (mut depth, mut pos) = (0_usize, 0);
    while let Some(at) = text.get(pos..).and_then(|rest| rest.find([':', '('])) {
        pos += at;
        match text.get(pos..pos + 2) {
            Some("(:") => depth += 1,
            Some(":)") => depth -= 1,
            _ => {
                pos += 1;
                continue;
            }
        }
        pos += 2;
        if depth == 0 {
            return Some(pos);
        }
    }
    None
}

/// A query with spaces in the place of everything that is no expression, such as comments and the text of elements, and
/// the offsets in strings. There is no answer if an element or comment does not end, as then nobody knows what comes
/// after it.
pub(crate) fn only_expressions(query: &str) -> Option<(String, Vec<RangeInclusive<usize>>)> {
    let found = Variables::new(query, Form::Query);
    if found.is_open {
        return None;
    }
    let mut bytes = query.as_bytes().to_vec();
    for range in found.others {
        bytes.get_mut(range)?.iter_mut().filter(|b| **b != b'\n').for_each(|b| *b = b' ');
    }
    Some((String::from_utf8(bytes).ok()?, found.texts))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// For every variable, which one it is: the place of its binding among all variables, or `-`.
    fn bound(text: &str, form: Form) -> String {
        let variables = Variables::new(text, form);
        // Every beginning can be on the screen as well.
        for (end, _) in text.char_indices() {
            Variables::new(&text[..end], form);
        }
        let place = |name: &Range<usize>| variables.names.iter().position(|n| n == name).unwrap().to_string();
        let shown = variables
            .names
            .iter()
            .map(|name| variables.binding(text, name.start).as_ref().map_or_else(|| "-".to_owned(), &place));
        shown.collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn expressions() {
        for (text, expected) in [
            ("$a", "-"),
            ("let $a := 1 return $a", "0 0"),
            ("let $a := $a return $a", "0 - 0"),
            ("(let $a := 1 return $a), $a", "0 0 -"),
            ("let $a := 1 return $a, $a", "0 0 -"),
            ("let $a := 1, $b := $a return $a + $b", "0 1 0 0 1"),
            ("let $a := 1 return let $a := $a + 1 return $a", "0 1 0 1"),
            ("for $a in 1, $b in $a return ($a, $b), $b", "0 1 0 0 1 -"),
            ("let $a := for $a in $a return $a return $a", "0 1 - 1 0"),
            ("let $a := for $b in 1 return $b, $c := $b return $c", "0 1 1 3 - 3"),
            ("some $a in b satisfies $a and $a", "0 0 0"),
            ("every $a in b, $c in $a satisfies $c = $a", "0 1 0 1 0"),
            ("if (let $a := 1 return $a) then $a else $a", "0 0 - -"),
            ("if (1) then let $a := 1 return $a else $a", "0 0 -"),
            ("if (1) then if (2) then let $a := 1 return $a else $a else $a", "0 0 - -"),
            ("function($a, $b as xs:int?) as item()* { $a + $b }, $a", "0 1 0 1 -"),
            ("function($a) { function($b) { $a, $b }, $b }", "0 1 0 1 -"),
            ("sort($s, (), function($a) { let $s := $a return $s })", "- 1 2 1 2"),
            ("map { 'a': let $a := 1 return $a, 'b': $a }", "0 0 -"),
            ("[let $a := 1 return $a, $a]", "0 0 -"),
            ("'$a', \"$b\", (: $c (: $d :) $e :) $f", "-"),
            ("'it''s $a' || $b", "-"),
            ("let $a := 1 return $a &lt; $a and '&amp;' = $a", "0 0 0 0"),
            ("let $a := &quot;$b&quot; return $a", "0 0"),
            ("let $Q{urn:a}a := 1 return $Q{urn:a}a, $a", "0 0 -"),
            ("for $a as element()* in b/* return $a", "0 0"),
            ("let $a := 2 * 3 return a/for/return/$a", "0 0"),
            ("let $a := let/return return $a", "0 0"),
            ("let $a:=1 return $a", "0 0"),
            ("a[let $a := 1 return $a][$a]", "0 0 -"),
            ("f(let $a := 1 return $a", "0 0"),
            (") $a ] } let $b := 1 return $b", "- 1 1"),
            // References to characters.
            ("let $a := 1&#10;return&#x20;$a", "0 0"),
            ("let&#xA;$a := &#34;it's $b&quot; return $a", "0 0"),
            ("let $a := '&#39;$b' || &#x22;'&#34; return ($a, '&lt;', $a)", "0 - 0 0"),
            ("let $a := '&amp;$b' return $a &#38; $a", "0 0 0"),
            ("let $a := 1 return $a &# $a &#x; $a &", "0 0 0 0"),
            // Comments are like white space.
            ("for (: a :) $x (: b (: c :) :) in 1 return $x", "0 0"),
            (
                "let $x := 1 return let (:$x:) $x (::) := $x return some (: :)(: :) $y in 1 satisfies $y = $x",
                "0 1 0 3 3 1",
            ),
            ("let (: $x := 1 return $x", ""),
            // Types with functions.
            ("function($a, $b as function(*)) as function(xs:int) as xs:int { $a, $b }", "0 1 0 1"),
            ("function($a) as function(function(a) as b, c) as d { $a }, $a", "0 0 -"),
            ("function($a as function(function(a) as b) as c, $b) { $a, $b }", "0 1 0 1"),
            ("let $f as function(a) as b := function($a) { $a } return $f", "0 1 1 0"),
        ] {
            assert_eq!(bound(text, Form::Expression), expected, "{text}");
        }
    }

    #[test]
    fn text_with_expressions() {
        for (text, expected) in [
            ("$a {$b} {{$c}} {let $d := 1 return $d}{$d}", "- 1 1 -"),
            ("it's {$a} \"{ '}$b' , $c }", "- -"),
            ("}} {", ""),
        ] {
            assert_eq!(bound(text, Form::Template), expected, "{text}");
        }
    }

    #[test]
    fn queries() {
        for (text, expected) in [
            ("for $a at $i in 1 where $i order by $a descending return ($a, $i)", "0 1 1 0 0 1"),
            ("for $a in 1 let $b := $a group by $c := $b, $a return $c", "0 1 0 3 1 0 3"),
            ("for $a in 1 count $n return $n", "0 1 1"),
            (
                "for tumbling window $w in 1 start $s at $p previous $q next $n when $s only end $e when $e return $w",
                "0 1 2 3 4 1 6 6 0",
            ),
            (
                "typeswitch ($x) case $a as xs:int return $a case $b as a | b return $b default $c return $c, $c",
                "- 1 1 3 3 5 5 -",
            ),
            ("switch ($x) case $a case $b return $a default return $b", "- - - - -"),
            ("declare function local:f($a, $b) { $a }; $b", "0 1 0 -"),
            ("declare function local:f($a) external; declare variable $b := { $a };", "0 - -"),
            (
                "let $a := 1 return <a b='$a {$a}' c=\"{{$a}}\">$a, isn't {$a}<b/><!-- $a --><![CDATA[{$a}]]><?p $a?>{$a}</a>, $a",
                "0 0 0 0 -",
            ),
            ("let $a := 1 return (<a>x, {<b>{$a}</b>, $a}</a>, $a)", "0 0 0 0"),
            ("let $a := 1 return $a <b and $a", "0 0 0"),
            ("let $a := 1 return if ($a < 2) then <c/> else $a", "0 0 0"),
            ("let $a := 1 return try { $a } catch * { $a }", "0 0 0"),
            ("for $a in 1, $b allowing empty in () return ($a, $b)", "0 1 0 1"),
            ("for $a as xs:int allowing empty at $i in () return ($a, $i)", "0 1 0 1"),
            ("for $a in 1 return (``[it's $b]``, $a, 'a')", "0 0"),
            ("let $a := 1 return ``[$a {$a} `{$a}`{$a} `{ '``[' , let $b := $a return $b }`]]``[$a]", "0 0 2 0 2 0"),
            ("let $a := 1 return ``[]`` || $a", "0 0"),
            ("declare variable $a := \"&amp;'\"; for $a in 1 return \"&quot;\" || $a", "- 1 1"),
        ] {
            assert_eq!(bound(text, Form::Query), expected, "{text}");
        }
    }

    /// The offsets where expressions can be are those with a dot below.
    #[test]
    fn places_for_expressions() {
        for (text, form, expected) in [
            ("1 (: a :) 'b' ", Form::Expression, "...      ..  .."),
            ("'it''s' 'a", Form::Expression, ".   .  ...."),
            ("a (: b", Form::Expression, "...    "),
            ("a{b}{{c}}{'d'}e", Form::Template, "  ..      .  .  "),
            ("1,<p a='{b}'>c{d}<e/></p>,1", Form::Query, "...      ..    ..        ..."),
        ] {
            let variables = Variables::new(text, form);
            let shown: String = (0..=text.len()).map(|i| if variables.is_code(i) { '.' } else { ' ' }).collect();
            assert_eq!(shown, expected, "{text}");
        }
    }

    #[test]
    fn expressions_of_queries() {
        for (text, expected) in [
            ("1 (: a (: b :) :) + 2", "1                 + 2"),
            ("<p>isn't {$a}</p> ; 'b'", "         {$a}     ; 'b'"),
            ("<p a='{1}' b=\"(:\">(: {{ {2}\n</p>, 3", "      {1}               {2}\n    , 3"),
            ("``[declare; `{ $a }` ' ]`` || 1", "             { $a }`       || 1"),
            ("1, <!--;-->", "1,         "),
        ] {
            assert_eq!(only_expressions(text).map(|(text, _)| text).as_deref(), Some(expected), "{text}");
        }
        for text in ["<p>", "<p>{1}", "<p a='", "``[ a"] {
            assert!(only_expressions(text).is_none(), "{text}");
        }
    }

    #[test]
    fn long_texts() {
        for part in [
            "(",
            "]",
            "let $a := ",
            "$a, ",
            "<a>",
            "{",
            "}",
            "'",
            "Q{",
            "&",
            "if (",
            "return ",
            "(:",
            "else ",
            "``[",
            "`{",
            "&#10;",
            "&quot;",
            "'&",
        ] {
            for form in [Form::Expression, Form::Template, Form::Query] {
                Variables::new(&part.repeat(50_000), form);
            }
        }
    }
}
