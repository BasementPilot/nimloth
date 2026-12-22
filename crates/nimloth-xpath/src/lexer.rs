//! The XPath 3.1 lexer (XPath 3.1 Appendix A.2).
//!
//! The lexer produces a flat token stream. Keywords are not reserved in
//! XPath, so every name is emitted as a name token and the parser decides
//! from context whether it is an operator, a keyword or a name test.
//! Comments `(: ... :)` nest and are treated as whitespace.

use nimloth_xdm::chars::{is_ncname_char, is_ncname_start_char, is_xml_whitespace};
use nimloth_xdm::{Error, Result, Span, WorkBudget, XmlVersion};

/// A punctuation symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Sym {
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,
    Comma,
    Dollar,
    Dot,
    DotDot,
    Slash,
    SlashSlash,
    At,
    Star,
    Plus,
    Minus,
    Pipe,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Precedes,
    Follows,
    Bang,
    Arrow,
    Question,
    Colon,
    ColonColon,
    Assign,
    Hash,
    /// `;` (XQuery)
    Semicolon,
    /// `%` (XQuery)
    Percent,
    /// `(#` (XQuery)
    Pragma,
    /// ``` ``[ ``` (XQuery)
    StringStart,
}

impl Sym {
    /// The symbol's text.
    pub fn text(self) -> &'static str {
        match self {
            Sym::LParen => "(",
            Sym::RParen => ")",
            Sym::LBracket => "[",
            Sym::RBracket => "]",
            Sym::LBrace => "{",
            Sym::RBrace => "}",
            Sym::Comma => ",",
            Sym::Dollar => "$",
            Sym::Dot => ".",
            Sym::DotDot => "..",
            Sym::Slash => "/",
            Sym::SlashSlash => "//",
            Sym::At => "@",
            Sym::Star => "*",
            Sym::Plus => "+",
            Sym::Minus => "-",
            Sym::Pipe => "|",
            Sym::Concat => "||",
            Sym::Eq => "=",
            Sym::Ne => "!=",
            Sym::Lt => "<",
            Sym::Le => "<=",
            Sym::Gt => ">",
            Sym::Ge => ">=",
            Sym::Precedes => "<<",
            Sym::Follows => ">>",
            Sym::Bang => "!",
            Sym::Arrow => "=>",
            Sym::Question => "?",
            Sym::Colon => ":",
            Sym::ColonColon => "::",
            Sym::Assign => ":=",
            Sym::Hash => "#",
            Sym::Semicolon => ";",
            Sym::Percent => "%",
            Sym::Pragma => "(#",
            Sym::StringStart => "``[",
        }
    }
}

/// A token.
#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    /// `IntegerLiteral` (raw digits).
    Integer(String),
    /// `DecimalLiteral` (raw text).
    Decimal(String),
    /// `DoubleLiteral` (raw text).
    Double(String),
    /// `StringLiteral` with escapes resolved.
    String(String),
    /// An unprefixed `NCName`.
    Name(String),
    /// A prefixed QName `prefix:local`.
    PrefixedName(String, String),
    /// A URI-qualified name `Q{uri}local`.
    UriName(String, String),
    /// `prefix:*`
    PrefixWildcard(String),
    /// `*:local`
    LocalWildcard(String),
    /// `Q{uri}*`
    UriWildcard(String),
    /// Punctuation.
    Sym(Sym),
    /// Characters that are no token: the lexer has the error.
    Invalid,
    /// End of input.
    Eof,
}

/// A token with its source span.
#[derive(Clone, Debug)]
pub struct Token {
    /// The token.
    pub tok: Tok,
    /// Its location.
    pub span: Span,
}

/// Tokenizes an XPath expression.
/// Takes steps from `budget`. Literals have the characters of `version`.
pub fn tokenize(source: &str, version: XmlVersion, budget: &WorkBudget) -> Result<Vec<Token>> {
    let mut lexer = Lexer { query: false, ..Lexer::of_query(source, version) };
    while !matches!(lexer.tokens.last(), Some(Token { tok: Tok::Eof, .. })) {
        lexer.next(budget)?;
    }
    Ok(lexer.tokens)
}

/// The lexer of XQuery. Constructors and pragmas contain text that has no
/// tokens, so that it only goes as far as the parser asks.
pub(crate) struct Lexer<'a> {
    pub src: &'a str,
    pub pos: usize,
    /// The tokens so far.
    pub tokens: Vec<Token>,
    /// Whether this is XQuery.
    query: bool,
    /// Which characters there are.
    pub version: XmlVersion,
    /// Why the last token is invalid.
    pub failure: Option<Error>,
}

fn syntax(message: impl Into<String>, start: usize, end: usize) -> Error {
    Error::new("XPST0003", message).with_span(Span::new(start, end))
}

impl<'a> Lexer<'a> {
    /// A lexer for XQuery.
    pub fn of_query(src: &'a str, version: XmlVersion) -> Self {
        Self { src, pos: 0, tokens: Vec::new(), query: true, version, failure: None }
    }

    /// Adds tokens until there are `count`, or until one after which the
    /// text may have no tokens.
    pub fn fill(&mut self, count: usize, budget: &WorkBudget) {
        while self.tokens.len() < count {
            let stop = [Sym::RBrace, Sym::Lt, Sym::Pragma, Sym::StringStart];
            let at = |i: usize| self.tokens.get(i).map(|t| &t.tok);
            match self.tokens.len().checked_sub(1).and_then(at) {
                Some(Tok::Eof | Tok::Invalid) => return,
                // The parser is at this token.
                Some(Tok::Sym(sym)) if stop.contains(sym) && self.tokens.len() + LOOKAHEAD > count => return,
                _ => {}
            }
            if let Err(e) = self.next(budget) {
                self.failure = Some(e);
                self.push(Tok::Invalid, self.pos);
            }
        }
    }

    /// Goes on at another place.
    pub fn restart(&mut self, pos: usize) {
        self.pos = pos;
        self.tokens.clear();
        self.failure = None;
    }
}

/// How many tokens from the current one on the parser looks at.
pub(crate) const LOOKAHEAD: usize = 4;

impl Lexer<'_> {
    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.src[self.pos..].chars().nth(offset)
    }

    fn rest(&self) -> &str {
        &self.src[self.pos..]
    }

    fn push(&mut self, tok: Tok, start: usize) {
        self.tokens.push(Token { tok, span: Span::new(start, self.pos) });
    }

    /// Reads one token.
    fn next(&mut self, budget: &WorkBudget) -> Result<()> {
        let before = self.pos;
        let result = self.read();
        budget.spend(1)?;
        budget.spend_text(self.pos - before)?;
        result
    }

    fn read(&mut self) -> Result<()> {
        self.skip_whitespace_and_comments()?;
        let start = self.pos;
        let Some(c) = self.peek() else {
            self.push(Tok::Eof, start);
            return Ok(());
        };
        if c.is_ascii_digit() || (c == '.' && self.peek_at(1).is_some_and(|d| d.is_ascii_digit())) {
            self.number()
        } else if c == '"' || c == '\'' {
            self.string(c)
        } else if c == 'Q' && self.peek_at(1) == Some('{') {
            self.uri_qualified_name()
        } else if is_ncname_start_char(c) {
            self.name()
        } else if c == '*' && self.peek_at(1) == Some(':') && self.peek_at(2).is_some_and(is_ncname_start_char) {
            self.pos += 2;
            let local = self.ncname();
            self.push(Tok::LocalWildcard(local), start);
            Ok(())
        } else {
            self.symbol(c)
        }
    }

    fn skip_whitespace_and_comments(&mut self) -> Result<()> {
        loop {
            match self.peek() {
                Some(c) if is_xml_whitespace(c) => self.pos += 1,
                Some('(') if self.peek_at(1) == Some(':') => self.comment()?,
                _ => return Ok(()),
            }
        }
    }

    /// Skips a (possibly nested) comment.
    fn comment(&mut self) -> Result<()> {
        let start = self.pos;
        self.pos += 2;
        let mut depth = 1usize;
        while depth > 0 {
            if self.rest().starts_with("(:") {
                depth += 1;
                self.pos += 2;
            } else if self.rest().starts_with(":)") {
                depth -= 1;
                self.pos += 2;
            } else {
                match self.peek() {
                    Some(c) => self.pos += c.len_utf8(),
                    None => return Err(syntax("unterminated comment", start, self.pos)),
                }
            }
        }
        Ok(())
    }

    fn digits(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
    }

    fn number(&mut self) -> Result<()> {
        let start = self.pos;
        self.digits();
        let mut is_decimal = false;
        if self.peek() == Some('.') && self.peek_at(1) != Some('.') {
            is_decimal = true;
            self.pos += 1;
            self.digits();
        }
        let mut is_double = false;
        if matches!(self.peek(), Some('e' | 'E')) {
            let save = self.pos;
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.digits();
                is_double = true;
            } else {
                self.pos = save;
            }
        }
        // A numeric literal must not be immediately followed by a name
        // character (XPath 3.1 §A.2.2, e.g. `10div 3`).
        if let Some(c) = self.peek() {
            if is_ncname_start_char(c) {
                return Err(syntax(
                    "a numeric literal must be separated from a following name by whitespace",
                    start,
                    self.pos + c.len_utf8(),
                ));
            }
        }
        let text = self.src[start..self.pos].to_owned();
        let tok = if is_double {
            Tok::Double(text)
        } else if is_decimal {
            Tok::Decimal(text)
        } else {
            Tok::Integer(text)
        };
        self.push(tok, start);
        Ok(())
    }

    fn string(&mut self, quote: char) -> Result<()> {
        let start = self.pos;
        self.pos += 1;
        let mut value = String::new();
        loop {
            match self.peek() {
                None => return Err(syntax("unterminated string literal", start, self.pos)),
                Some(c) if c == quote => {
                    self.pos += 1;
                    if self.peek() == Some(quote) {
                        value.push(quote);
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                Some('&') if self.query => value.push(self.reference()?),
                Some(c) => {
                    if !self.version.allows(c) {
                        return Err(syntax("invalid character in string literal", self.pos, self.pos + c.len_utf8()));
                    }
                    value.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        self.push(Tok::String(value), start);
        Ok(())
    }

    /// A predefined entity reference or character reference (XQuery 3.1
    /// §3.1.1), from the `&` on.
    pub fn reference(&mut self) -> Result<char> {
        let start = self.pos;
        // References are not limited in length, as there can be zeros before a number.
        let name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'&' | b'#');
        let length = self.rest().bytes().take_while(name).count();
        let end = self.rest()[length..].starts_with(';').then_some(start + length + 1);
        let invalid = |end| syntax("'&' must start an entity or character reference", start, end);
        let end = end.ok_or_else(|| invalid(start + 1))?;
        let name = self.src.get(start + 1..end - 1).unwrap_or_default();
        self.pos = end;
        let number = match name {
            "lt" => return Ok('<'),
            "gt" => return Ok('>'),
            "amp" => return Ok('&'),
            "quot" => return Ok('"'),
            "apos" => return Ok('\''),
            _ => name.strip_prefix('#').ok_or_else(|| invalid(end))?,
        };
        let (digits, radix) = match number.strip_prefix('x') {
            Some(hex) => (hex, 16),
            None => (number, 10),
        };
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            return Err(invalid(end));
        }
        let c = u32::from_str_radix(digits, radix).ok().and_then(char::from_u32).filter(|c| self.version.allows(*c));
        c.ok_or_else(|| {
            let message = format!("the character reference &{name}; is not an XML character");
            Error::new("XQST0090", message).with_span(Span::new(start, end))
        })
    }

    fn ncname(&mut self) -> String {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if is_ncname_char(c) {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
        self.src[start..self.pos].to_owned()
    }

    fn name(&mut self) -> Result<()> {
        let start = self.pos;
        let first = self.ncname();
        if self.peek() == Some(':') {
            match self.peek_at(1) {
                Some(c) if is_ncname_start_char(c) => {
                    self.pos += 1;
                    let local = self.ncname();
                    self.push(Tok::PrefixedName(first, local), start);
                    return Ok(());
                }
                Some('*') => {
                    self.pos += 2;
                    self.push(Tok::PrefixWildcard(first), start);
                    return Ok(());
                }
                _ => {}
            }
        }
        self.push(Tok::Name(first), start);
        Ok(())
    }

    fn uri_qualified_name(&mut self) -> Result<()> {
        let start = self.pos;
        self.pos += 2;
        let mut uri = String::new();
        loop {
            match self.peek() {
                Some('}') => break,
                Some('&') if self.query => uri.push(self.reference()?),
                Some('{') => return Err(syntax("'{' is not allowed in a URIQualifiedName", start, self.pos + 1)),
                Some(c) => {
                    uri.push(c);
                    self.pos += c.len_utf8();
                }
                None => return Err(syntax("unterminated URIQualifiedName", start, self.pos)),
            }
        }
        let uri = nimloth_xdm::chars::collapse_whitespace(&uri);
        self.pos += 1;
        match self.peek() {
            Some('*') => {
                self.pos += 1;
                self.push(Tok::UriWildcard(uri), start);
            }
            Some(c) if is_ncname_start_char(c) => {
                let local = self.ncname();
                self.push(Tok::UriName(uri, local), start);
            }
            _ => return Err(syntax("expected a local name after Q{...}", start, self.pos)),
        }
        Ok(())
    }

    fn symbol(&mut self, c: char) -> Result<()> {
        let start = self.pos;
        let two = |s: &str| self.rest().starts_with(s);
        let (sym, len) = if self.query && two("(#") {
            (Sym::Pragma, 2)
        } else if self.query && two("``[") {
            (Sym::StringStart, 3)
        } else if two("//") {
            (Sym::SlashSlash, 2)
        } else if two("||") {
            (Sym::Concat, 2)
        } else if two("!=") {
            (Sym::Ne, 2)
        } else if two("<=") {
            (Sym::Le, 2)
        } else if two(">=") {
            (Sym::Ge, 2)
        } else if two("<<") {
            (Sym::Precedes, 2)
        } else if two(">>") {
            (Sym::Follows, 2)
        } else if two("=>") {
            (Sym::Arrow, 2)
        } else if two("::") {
            (Sym::ColonColon, 2)
        } else if two(":=") {
            (Sym::Assign, 2)
        } else if two("..") {
            (Sym::DotDot, 2)
        } else {
            let sym = match c {
                '(' => Sym::LParen,
                ')' => Sym::RParen,
                '[' => Sym::LBracket,
                ']' => Sym::RBracket,
                '{' => Sym::LBrace,
                '}' => Sym::RBrace,
                ',' => Sym::Comma,
                '$' => Sym::Dollar,
                '.' => Sym::Dot,
                '/' => Sym::Slash,
                '@' => Sym::At,
                '*' => Sym::Star,
                '+' => Sym::Plus,
                '-' => Sym::Minus,
                '|' => Sym::Pipe,
                '=' => Sym::Eq,
                '<' => Sym::Lt,
                '>' => Sym::Gt,
                '!' => Sym::Bang,
                '?' => Sym::Question,
                ':' => Sym::Colon,
                '#' => Sym::Hash,
                ';' if self.query => Sym::Semicolon,
                '%' if self.query => Sym::Percent,
                other => {
                    return Err(syntax(
                        format!("unexpected character '{}'", other.escape_default()),
                        start,
                        start + other.len_utf8(),
                    ));
                }
            };
            (sym, 1)
        };
        self.pos += len;
        self.push(Tok::Sym(sym), start);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lex(source: &str) -> Result<Vec<Token>> {
        tokenize(source, XmlVersion::V1_0, &WorkBudget::unlimited())
    }

    fn toks(s: &str) -> Vec<Tok> {
        lex(s).unwrap().into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn numbers() {
        assert_eq!(
            toks("1 2.5 .5 1e3 1.5E-2"),
            vec![
                Tok::Integer("1".into()),
                Tok::Decimal("2.5".into()),
                Tok::Decimal(".5".into()),
                Tok::Double("1e3".into()),
                Tok::Double("1.5E-2".into()),
                Tok::Eof
            ]
        );
        assert!(lex("10div 3").unwrap_err().is("XPST0003"));
        assert_eq!(toks("1..2")[0], Tok::Integer("1".into()));
    }

    #[test]
    fn names() {
        assert_eq!(
            toks("a:b a:* *:b Q{urn:x}y Q{}*"),
            vec![
                Tok::PrefixedName("a".into(), "b".into()),
                Tok::PrefixWildcard("a".into()),
                Tok::LocalWildcard("b".into()),
                Tok::UriName("urn:x".into(), "y".into()),
                Tok::UriWildcard(String::new()),
                Tok::Eof
            ]
        );
        assert_eq!(toks("child::a")[1], Tok::Sym(Sym::ColonColon));
        assert_eq!(toks("a-b")[0], Tok::Name("a-b".into()));
        assert_eq!(toks("a - b").len(), 4);
    }

    #[test]
    fn strings_and_comments() {
        assert_eq!(
            toks("'it''s' \"say \"\"hi\"\"\""),
            vec![Tok::String("it's".into()), Tok::String("say \"hi\"".into()), Tok::Eof]
        );
        assert_eq!(toks("1 (: a (: nested :) comment :) + 2").len(), 4);
        assert!(lex("(: open").unwrap_err().is("XPST0003"));
        assert!(lex("'open").unwrap_err().is("XPST0003"));
    }

    #[test]
    fn symbols() {
        assert_eq!(
            toks("//a||b!=c<<d=>e"),
            vec![
                Tok::Sym(Sym::SlashSlash),
                Tok::Name("a".into()),
                Tok::Sym(Sym::Concat),
                Tok::Name("b".into()),
                Tok::Sym(Sym::Ne),
                Tok::Name("c".into()),
                Tok::Sym(Sym::Precedes),
                Tok::Name("d".into()),
                Tok::Sym(Sym::Arrow),
                Tok::Name("e".into()),
                Tok::Eof
            ]
        );
        assert!(lex("1 ; 2").unwrap_err().is("XPST0003"));
    }
}
