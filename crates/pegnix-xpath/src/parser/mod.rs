//! Recursive-descent parser for the XPath 3.1 grammar (Appendix A.1).
//!
//! Every production is a method; operator precedence follows the grammar's
//! nesting (XPath 3.1 §A.4). XQuery-only and XSLT-only syntax is rejected.

mod expr;
mod names;
mod path;
mod types;

use pegnix_xdm::types::{ItemType, SequenceType};
use pegnix_xdm::{Error, Result, Span, WorkBudget};

use crate::ast::Expr;
use crate::lexer::{Sym, Tok, Token, tokenize};
use crate::static_context::StaticContext;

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
    let tokens = tokenize(source, budget)?;
    let guard = pegnix_xdm::stack::StackGuard::new(context.max_stack_bytes());
    let mut parser = Parser { tokens, pos: 0, context, depth: 0, guard, budget };
    let result = parse(&mut parser)?;
    if !matches!(parser.peek(), Tok::Eof) {
        return Err(parser.unexpected(end));
    }
    Ok(result)
}

pub(crate) struct Parser<'a> {
    tokens: Vec<Token>,
    pos: usize,
    context: &'a StaticContext,
    depth: usize,
    guard: pegnix_xdm::stack::StackGuard,
    budget: &'a WorkBudget,
}

impl Parser<'_> {
    fn token(&self, offset: usize) -> &Token {
        let i = (self.pos + offset).min(self.tokens.len().saturating_sub(1));
        &self.tokens[i]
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
        self.tokens.get(self.pos.wrapping_sub(1)).map_or(Span::default(), |t| t.span)
    }

    fn advance(&mut self) -> Token {
        let token = self.token(0).clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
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

    fn at_keyword(&self, keyword: &str) -> bool {
        matches!(self.peek(), Tok::Name(n) if n == keyword)
    }

    fn expect_keyword(&mut self, keyword: &str) -> Result<Span> {
        if self.at_keyword(keyword) { Ok(self.advance().span) } else { Err(self.unexpected(&format!("'{keyword}'"))) }
    }

    #[inline(never)]
    fn unexpected(&self, expected: &str) -> Error {
        let found = match self.peek() {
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
            return Err(Error::limit(format!("expression nesting exceeds {MAX_NESTING} levels")).with_span(self.span()));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }
}
