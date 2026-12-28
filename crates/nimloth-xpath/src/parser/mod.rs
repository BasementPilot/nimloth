//! Recursive-descent parser for the XPath 3.1 grammar (Appendix A.1) and that
//! of XQuery 3.1, which extends it.
//!
//! Every production is a method; operator precedence follows the grammar's
//! nesting (XPath 3.1 §A.4). In XPath, the syntax of XQuery is rejected.

mod construct;
mod expr;
mod flwor;
mod names;
mod path;
mod prolog;
mod types;

use std::borrow::Cow;
use std::collections::HashMap;

use nimloth_xdm::types::{ItemType, SequenceType};
use nimloth_xdm::{Error, ErrorCategory, Result, Span, WorkBudget};

use crate::ast::Expr;
use crate::ast::query::Namespace;
use crate::lexer::{LOOKAHEAD, Lexer, Sym, Tok, Token, tokenize};
use crate::static_context::StaticContext;
pub use prolog::{SchemaLoader, normalize_line_ends, parse_module};

/// Maximum syntactic nesting depth. Together with the measured stack budget
/// (`StaticContext::set_max_stack_bytes`) it protects against stack
/// overflow on adversarial input; it also bounds the AST depth, which keeps
/// dropping the tree safe.
const MAX_NESTING: usize = 200;

/// Parses an XPath 3.1 expression, resolving names against `context`.
/// Takes steps from `budget`.
pub fn parse(source: &str, context: &StaticContext, budget: &WorkBudget) -> Result<Expr> {
    parse_all(source, context, budget, "end of expression", |p| p.expr())
}

/// Parses an item type such as `document-node(element(a))`.
pub(crate) fn parse_item_type(source: &str, context: &StaticContext) -> Result<ItemType> {
    parse_all(source, context, &context.budget(), "end of item type", |p| p.item_type()).map_err(|e| e.locate(source))
}

/// Parses a sequence type such as `xs:integer*`.
pub(crate) fn parse_sequence_type(source: &str, context: &StaticContext) -> Result<SequenceType> {
    parse_all(source, context, &context.budget(), "end of type", |p| p.sequence_type()).map_err(|e| e.locate(source))
}

fn parse_all<T>(
    source: &str,
    context: &StaticContext,
    budget: &WorkBudget,
    end: &str,
    parse: impl FnOnce(&mut Parser<'_>) -> Result<T>,
) -> Result<T> {
    let mut lexer = Lexer::of_query(source, context.xml_version());
    lexer.tokens = tokenize(source, context.xml_version(), budget)?;
    let mut parser = Parser::new(lexer, context, budget);
    let result = parse(&mut parser)?;
    if !matches!(parser.peek(), Tok::Eof) {
        return Err(parser.unexpected(end));
    }
    Ok(result)
}

pub(crate) struct Parser<'a> {
    lexer: Lexer<'a>,
    pos: usize,
    /// The token before the current one.
    last: Span,
    context: Cow<'a, StaticContext>,
    depth: usize,
    guard: nimloth_xdm::stack::StackGuard,
    budget: &'a WorkBudget,
    /// Whether this is XQuery, whose tokens are read when they are needed.
    query: bool,
    /// The namespace declaration attributes around the current place.
    declared: Vec<Namespace>,
    /// The declarations of the start tags that were read before their
    /// enclosed expressions, by position.
    tags: HashMap<usize, Vec<Namespace>>,
    /// Whether prefixes may be unknown, because declarations can follow.
    lenient: usize,
}

impl<'a> Parser<'a> {
    fn new(lexer: Lexer<'a>, context: &'a StaticContext, budget: &'a WorkBudget) -> Self {
        Self {
            lexer,
            pos: 0,
            last: Span::default(),
            context: Cow::Borrowed(context),
            depth: 0,
            guard: nimloth_xdm::stack::StackGuard::new(context.max_stack_bytes()),
            budget,
            query: false,
            declared: Vec::new(),
            tags: HashMap::new(),
            lenient: 0,
        }
    }
}

impl Parser<'_> {
    fn token(&self, offset: usize) -> &Token {
        static NOTHING: Token = Token { tok: Tok::Eof, span: Span::new(0, 0) };
        let tokens = &self.lexer.tokens;
        tokens.get((self.pos + offset).min(tokens.len().saturating_sub(1))).unwrap_or(&NOTHING)
    }

    fn peek(&self) -> &Tok {
        &self.token(0).tok
    }

    fn peek_at(&self, offset: usize) -> &Tok {
        &self.token(offset).tok
    }

    fn span(&self) -> Span {
        self.token(0).span
    }

    /// The span of the most recently consumed token.
    fn last_span(&self) -> Span {
        self.last
    }

    fn advance(&mut self) -> Token {
        let token = self.token(0).clone();
        self.last = token.span;
        if !matches!(token.tok, Tok::Eof | Tok::Invalid) {
            self.pos += 1;
            if self.query {
                self.lexer.fill(self.pos + LOOKAHEAD, self.budget);
            }
        }
        token
    }

    fn at_sym(&self, sym: Sym) -> bool {
        matches!(self.peek(), Tok::Sym(s) if *s == sym)
    }

    fn eat_sym(&mut self, sym: Sym) -> bool {
        if self.at_sym(sym) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, sym: Sym) -> Result<Span> {
        if self.at_sym(sym) { Ok(self.advance().span) } else { Err(self.unexpected(&format!("'{}'", sym.text()))) }
    }

    /// Goes on with the tokens from a place in the source on.
    fn resume(&mut self, at: usize) {
        self.lexer.restart(at);
        self.pos = 0;
        self.lexer.fill(LOOKAHEAD, self.budget);
    }

    fn at_keyword(&self, keyword: &str) -> bool {
        matches!(self.peek(), Tok::Name(n) if n == keyword)
    }

    fn expect_keyword(&mut self, keyword: &str) -> Result<Span> {
        if self.at_keyword(keyword) { Ok(self.advance().span) } else { Err(self.unexpected(&format!("'{keyword}'"))) }
    }

    /// The error to report if the parser found one: where the steps ran out
    /// for reading tokens, what it has seen is not all there is.
    fn first_error(&self, error: Error) -> Error {
        match &self.lexer.failure {
            Some(failure) if failure.category() == ErrorCategory::Limit => failure.clone(),
            _ => error,
        }
    }

    #[inline(never)]
    fn unexpected(&self, expected: &str) -> Error {
        if let (Tok::Invalid, Some(error)) = (self.peek(), &self.lexer.failure) {
            return error.clone();
        }
        let found = match self.peek() {
            Tok::Invalid => "invalid characters".to_owned(),
            Tok::Eof => "end of expression".to_owned(),
            Tok::Integer(s) | Tok::Decimal(s) | Tok::Double(s) => format!("number {s}"),
            Tok::String(s) => format!("string literal \"{s}\""),
            Tok::Name(n) => format!("'{n}'"),
            Tok::PrefixedName(p, l) => format!("'{p}:{l}'"),
            Tok::UriName(u, l) => format!("'Q{{{u}}}{l}'"),
            Tok::PrefixWildcard(p) => format!("'{p}:*'"),
            Tok::LocalWildcard(l) => format!("'*:{l}'"),
            Tok::UriWildcard(u) => format!("'Q{{{u}}}*'"),
            Tok::Sym(s) => format!("'{}'", s.text()),
        };
        Error::new("XPST0003", format!("syntax error: expected {expected}, found {found}")).with_span(self.span())
    }

    fn enter(&mut self) -> Result<()> {
        self.budget.spend(1)?;
        self.depth += 1;
        if self.depth > MAX_NESTING || self.guard.exhausted() {
            let message = match self.depth > MAX_NESTING {
                true => format!("expression nesting exceeds {MAX_NESTING} levels"),
                false => format!("the stack budget permits no more than {} levels of nesting here", self.depth - 1),
            };
            return Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, message).with_span(self.span()));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }
}
