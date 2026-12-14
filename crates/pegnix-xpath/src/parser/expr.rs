//! Expression productions from `Expr` down to `PrimaryExpr`.

use std::sync::Arc;

use pegnix_xdm::atomic::{ArithmeticOp, ComparisonOp};
use pegnix_xdm::{Decimal, Error, Integer, Result, Span};

use super::Parser;
use super::names::NameKind;
use crate::ast::{BinaryOp, Expr, ExprKind};
use crate::lexer::{Sym, Tok};

/// Unprefixed names that cannot be used as function names (§A.3).
pub(super) const RESERVED_FUNCTION_NAMES: &[&str] = &[
    "array",
    "attribute",
    "comment",
    "document-node",
    "element",
    "empty-sequence",
    "function",
    "if",
    "item",
    "map",
    "namespace-node",
    "node",
    "processing-instruction",
    "schema-attribute",
    "schema-element",
    "switch",
    "text",
    "typeswitch",
];

/// Precedence of comparison operators (non-associative).
const COMPARISON: u8 = 3;
/// Precedence of `to` (non-associative).
const RANGE: u8 = 5;

fn boxed(e: Expr) -> Box<Expr> {
    Box::new(e)
}

fn binary(op: BinaryOp, lhs: Expr, rhs: Expr) -> Expr {
    let span = lhs.span.to(rhs.span);
    Expr::new(ExprKind::Binary { op, lhs: boxed(lhs), rhs: boxed(rhs) }, span)
}

impl Parser<'_> {
    /// `Expr ::= ExprSingle ("," ExprSingle)*`
    pub(super) fn expr(&mut self) -> Result<Expr> {
        let first = self.expr_single()?;
        if !self.at_sym(Sym::Comma) {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.eat_sym(Sym::Comma) {
            items.push(self.expr_single()?);
        }
        let span = items[0].span.to(items[items.len() - 1].span);
        Ok(Expr::new(ExprKind::Sequence(items), span))
    }

    /// `ExprSingle ::= ForExpr | LetExpr | QuantifiedExpr | IfExpr | OrExpr`
    pub(super) fn expr_single(&mut self) -> Result<Expr> {
        self.enter()?;
        let followed_by_var = matches!(self.peek_at(1), Tok::Sym(Sym::Dollar));
        let result = if self.at_keyword("for") && followed_by_var {
            self.for_expr()
        } else if self.at_keyword("let") && followed_by_var {
            self.let_expr()
        } else if (self.at_keyword("some") || self.at_keyword("every")) && followed_by_var {
            self.quantified_expr()
        } else if self.at_keyword("if") && matches!(self.peek_at(1), Tok::Sym(Sym::LParen)) {
            self.if_expr()
        } else {
            self.operator_expr(1)
        };
        self.leave();
        result
    }

    fn var_name(&mut self) -> Result<pegnix_xdm::QName> {
        self.expect_sym(Sym::Dollar)?;
        self.eqname(NameKind::None)
    }

    #[inline(never)]
    fn for_expr(&mut self) -> Result<Expr> {
        let start = self.expect_keyword("for")?;
        let mut bindings = Vec::new();
        loop {
            let var = Box::new(self.var_name()?);
            self.expect_keyword("in")?;
            bindings.push((var, self.expr_single()?));
            if !self.eat_sym(Sym::Comma) {
                break;
            }
        }
        self.expect_keyword("return")?;
        let mut body = self.expr_single()?;
        for (var, input) in bindings.into_iter().rev() {
            let span = start.to(body.span);
            body = Expr::new(ExprKind::For { var, input: boxed(input), body: boxed(body) }, span);
        }
        Ok(body)
    }

    #[inline(never)]
    fn let_expr(&mut self) -> Result<Expr> {
        let start = self.expect_keyword("let")?;
        let mut bindings = Vec::new();
        loop {
            let var = Box::new(self.var_name()?);
            self.expect_sym(Sym::Assign)?;
            bindings.push((var, self.expr_single()?));
            if !self.eat_sym(Sym::Comma) {
                break;
            }
        }
        self.expect_keyword("return")?;
        let mut body = self.expr_single()?;
        for (var, value) in bindings.into_iter().rev() {
            let span = start.to(body.span);
            body = Expr::new(ExprKind::Let { var, value: boxed(value), body: boxed(body) }, span);
        }
        Ok(body)
    }

    #[inline(never)]
    fn quantified_expr(&mut self) -> Result<Expr> {
        let every = self.at_keyword("every");
        let start = self.advance().span;
        let mut bindings = Vec::new();
        loop {
            let var = Box::new(self.var_name()?);
            self.expect_keyword("in")?;
            bindings.push((var, self.expr_single()?));
            if !self.eat_sym(Sym::Comma) {
                break;
            }
        }
        self.expect_keyword("satisfies")?;
        let mut body = self.expr_single()?;
        for (var, input) in bindings.into_iter().rev() {
            let span = start.to(body.span);
            body = Expr::new(ExprKind::Quantified { every, var, input: boxed(input), body: boxed(body) }, span);
        }
        Ok(body)
    }

    #[inline(never)]
    fn if_expr(&mut self) -> Result<Expr> {
        let start = self.expect_keyword("if")?;
        self.expect_sym(Sym::LParen)?;
        let condition = self.expr()?;
        self.expect_sym(Sym::RParen)?;
        self.expect_keyword("then")?;
        let then_branch = self.expr_single()?;
        self.expect_keyword("else")?;
        let else_branch = self.expr_single()?;
        let span = start.to(else_branch.span);
        Ok(Expr::new(
            ExprKind::If {
                condition: boxed(condition),
                then_branch: boxed(then_branch),
                else_branch: boxed(else_branch),
            },
            span,
        ))
    }

    /// The binary operator at the current position and its precedence
    /// (XPath 3.1 §A.4, lowest first).
    #[inline(never)]
    fn binary_operator(&self) -> Option<(BinaryOp, u8)> {
        Some(match self.peek() {
            Tok::Sym(Sym::Eq) => (BinaryOp::General(ComparisonOp::Eq), COMPARISON),
            Tok::Sym(Sym::Ne) => (BinaryOp::General(ComparisonOp::Ne), COMPARISON),
            Tok::Sym(Sym::Lt) => (BinaryOp::General(ComparisonOp::Lt), COMPARISON),
            Tok::Sym(Sym::Le) => (BinaryOp::General(ComparisonOp::Le), COMPARISON),
            Tok::Sym(Sym::Gt) => (BinaryOp::General(ComparisonOp::Gt), COMPARISON),
            Tok::Sym(Sym::Ge) => (BinaryOp::General(ComparisonOp::Ge), COMPARISON),
            Tok::Sym(Sym::Precedes) => (BinaryOp::Precedes, COMPARISON),
            Tok::Sym(Sym::Follows) => (BinaryOp::Follows, COMPARISON),
            Tok::Sym(Sym::Concat) => (BinaryOp::Concat, 4),
            Tok::Sym(Sym::Plus) => (BinaryOp::Arithmetic(ArithmeticOp::Add), 6),
            Tok::Sym(Sym::Minus) => (BinaryOp::Arithmetic(ArithmeticOp::Subtract), 6),
            Tok::Sym(Sym::Star) => (BinaryOp::Arithmetic(ArithmeticOp::Multiply), 7),
            Tok::Sym(Sym::Pipe) => (BinaryOp::Union, 8),
            Tok::Name(n) => match n.as_str() {
                "or" => (BinaryOp::Or, 1),
                "and" => (BinaryOp::And, 2),
                "eq" => (BinaryOp::Value(ComparisonOp::Eq), COMPARISON),
                "ne" => (BinaryOp::Value(ComparisonOp::Ne), COMPARISON),
                "lt" => (BinaryOp::Value(ComparisonOp::Lt), COMPARISON),
                "le" => (BinaryOp::Value(ComparisonOp::Le), COMPARISON),
                "gt" => (BinaryOp::Value(ComparisonOp::Gt), COMPARISON),
                "ge" => (BinaryOp::Value(ComparisonOp::Ge), COMPARISON),
                "is" => (BinaryOp::Is, COMPARISON),
                "to" => (BinaryOp::Range, RANGE),
                "div" => (BinaryOp::Arithmetic(ArithmeticOp::Divide), 7),
                "idiv" => (BinaryOp::Arithmetic(ArithmeticOp::IntegerDivide), 7),
                "mod" => (BinaryOp::Arithmetic(ArithmeticOp::Modulo), 7),
                "union" => (BinaryOp::Union, 8),
                "intersect" => (BinaryOp::Intersect, 9),
                "except" => (BinaryOp::Except, 9),
                _ => return None,
            },
            _ => return None,
        })
    }

    /// `OrExpr` down to `IntersectExceptExpr` by precedence climbing: one
    /// stack frame per precedence level actually used instead of one per
    /// grammar production, keeping deep nesting cheap. Operators are
    /// left-associative except comparisons and `to`, which do not associate.
    pub(super) fn operator_expr(&mut self, min_precedence: u8) -> Result<Expr> {
        let mut lhs = self.typed_operand()?;
        let mut grown = 0;
        while let Some((op, precedence)) = self.binary_operator() {
            if precedence < min_precedence {
                break;
            }
            self.advance();
            let rhs = self.operator_expr(precedence + 1)?;
            lhs = binary(op, lhs, rhs);
            self.enter()?;
            grown += 1;
            let non_associative = precedence == COMPARISON || precedence == RANGE;
            if non_associative && self.binary_operator().is_some_and(|(_, p)| p == precedence) {
                return Err(self.unexpected("an operator that is not a comparison or 'to'"));
            }
        }
        self.depth -= grown;
        Ok(lhs)
    }

    fn keyword_pair(&self, first: &str, second: &str) -> bool {
        self.at_keyword(first) && matches!(self.peek_at(1), Tok::Name(n) if n == second)
    }

    /// `InstanceofExpr` down to `SimpleMapExpr` in a single function:
    /// unary signs, the simple map operator, arrows and the type operators
    /// are all parsed with loops here rather than with one recursive
    /// function per grammar production, which keeps the stack cost of each
    /// nesting level low.
    fn typed_operand(&mut self) -> Result<Expr> {
        // UnaryExpr ::= ("-" | "+")* ValueExpr
        let start = self.span();
        let mut signs = Vec::new();
        loop {
            if self.eat_sym(Sym::Minus) {
                signs.push(true);
            } else if self.eat_sym(Sym::Plus) {
                signs.push(false);
            } else {
                break;
            }
            self.enter()?;
        }
        // SimpleMapExpr ::= PathExpr ("!" PathExpr)*
        let mut expr = self.path_expr()?;
        let mut grown = signs.len();
        while self.eat_sym(Sym::Bang) {
            let rhs = self.path_expr()?;
            let span = expr.span.to(rhs.span);
            expr = Expr::new(ExprKind::SimpleMap { lhs: boxed(expr), rhs: boxed(rhs) }, span);
            self.enter()?;
            grown += 1;
        }
        for negate in signs.into_iter().rev() {
            let span = start.to(expr.span);
            expr = Expr::new(ExprKind::Unary { negate, operand: boxed(expr) }, span);
        }
        // ArrowExpr: `E => f(a, b)` is rewritten to `f(E, a, b)`.
        while self.at_sym(Sym::Arrow) {
            let arrow = self.advance().span;
            if !Self::is_eqname(self.peek()) {
                return Err(self.unsupported("dynamic arrow function specifiers", arrow.to(self.span())));
            }
            let name = Box::new(self.eqname(NameKind::Function)?);
            let mut args = vec![expr];
            args.extend(self.argument_list()?);
            let span = args[0].span.to(self.last_span());
            expr = Expr::new(ExprKind::FunctionCall { name, args }, span);
            self.enter()?;
            grown += 1;
        }
        let expr = self.type_operators(expr)?;
        self.depth -= grown;
        Ok(expr)
    }

    /// `cast as`, `castable as`, `treat as` and `instance of`, at most one
    /// of each, in grammar order.
    #[inline(never)]
    fn type_operators(&mut self, mut expr: Expr) -> Result<Expr> {
        if self.keyword_pair("cast", "as") {
            self.advance();
            self.advance();
            let (target, optional) = self.single_type()?;
            let span = expr.span.to(self.last_span());
            expr = Expr::new(ExprKind::CastAs { expr: boxed(expr), target, optional }, span);
        }
        if self.keyword_pair("castable", "as") {
            self.advance();
            self.advance();
            let (target, optional) = self.single_type()?;
            let span = expr.span.to(self.last_span());
            expr = Expr::new(ExprKind::CastableAs { expr: boxed(expr), target, optional }, span);
        }
        if self.keyword_pair("treat", "as") {
            self.advance();
            self.advance();
            let ty = Box::new(self.sequence_type()?);
            let span = expr.span.to(self.last_span());
            expr = Expr::new(ExprKind::TreatAs { expr: boxed(expr), ty }, span);
        }
        if self.keyword_pair("instance", "of") {
            self.advance();
            self.advance();
            let ty = Box::new(self.sequence_type()?);
            let span = expr.span.to(self.last_span());
            expr = Expr::new(ExprKind::InstanceOf { expr: boxed(expr), ty }, span);
        }
        Ok(expr)
    }

    /// `ArgumentList ::= "(" (Argument ("," Argument)*)? ")"`
    pub(super) fn argument_list(&mut self) -> Result<Vec<Expr>> {
        self.expect_sym(Sym::LParen)?;
        let mut args = Vec::new();
        if self.eat_sym(Sym::RParen) {
            return Ok(args);
        }
        loop {
            if self.at_sym(Sym::Question) && matches!(self.peek_at(1), Tok::Sym(Sym::Comma | Sym::RParen)) {
                return Err(self.unsupported("argument placeholders (partial function application)", self.span()));
            }
            args.push(self.expr_single()?);
            if self.eat_sym(Sym::RParen) {
                return Ok(args);
            }
            self.expect_sym(Sym::Comma)?;
        }
    }

    /// `PostfixExpr ::= PrimaryExpr (Predicate | ArgumentList | Lookup)*`
    pub(super) fn postfix_expr(&mut self) -> Result<Expr> {
        let mut expr = self.primary_expr()?;
        let mut grown = 0;
        loop {
            if self.at_sym(Sym::LBracket) {
                let predicate = self.predicate()?;
                let span = expr.span.to(self.last_span());
                expr = Expr::new(ExprKind::Filter { base: boxed(expr), predicate: boxed(predicate) }, span);
                self.enter()?;
                grown += 1;
            } else if self.at_sym(Sym::LParen) {
                return Err(self.unsupported("dynamic function calls", self.span()));
            } else if self.at_sym(Sym::Question) {
                return Err(self.unsupported("lookup expressions", self.span()));
            } else {
                self.depth -= grown;
                return Ok(expr);
            }
        }
    }

    /// `Predicate ::= "[" Expr "]"`
    pub(super) fn predicate(&mut self) -> Result<Expr> {
        self.expect_sym(Sym::LBracket)?;
        let e = self.expr()?;
        self.expect_sym(Sym::RBracket)?;
        Ok(e)
    }

    fn primary_expr(&mut self) -> Result<Expr> {
        let span = self.span();
        let tok = self.peek().clone();
        match tok {
            Tok::Integer(text) => {
                self.advance();
                let value = Integer::parse(&text).map_err(|_| literal_too_large(&text, span))?;
                Ok(Expr::new(ExprKind::Integer(value), span))
            }
            Tok::Decimal(text) => {
                self.advance();
                // Fractional digits beyond the supported precision are
                // rounded; an integer part that does not fit is an overflow.
                let value = Decimal::parse_rounded(&text).map_err(|_| literal_too_large(&text, span))?;
                Ok(Expr::new(ExprKind::Decimal(value), span))
            }
            Tok::Double(text) => {
                self.advance();
                let value: f64 = text.parse().map_err(|_| literal_too_large(&text, span))?;
                Ok(Expr::new(ExprKind::Double(value), span))
            }
            Tok::String(s) => {
                self.advance();
                Ok(Expr::new(ExprKind::String(Arc::from(s)), span))
            }
            Tok::Sym(Sym::Dollar) => {
                let name = self.var_name()?;
                Ok(Expr::new(ExprKind::VarRef(name), span.to(self.last_span())))
            }
            Tok::Sym(Sym::LParen) => {
                self.advance();
                if self.eat_sym(Sym::RParen) {
                    return Ok(Expr::new(ExprKind::Sequence(Vec::new()), span.to(self.last_span())));
                }
                let mut inner = self.expr()?;
                let end = self.expect_sym(Sym::RParen)?;
                inner.span = span.to(end);
                // A predicate after the parentheses becomes a Filter (in
                // document order), never a step predicate (in axis order).
                Ok(inner)
            }
            Tok::Sym(Sym::Dot) => {
                self.advance();
                Ok(Expr::new(ExprKind::ContextItem, span))
            }
            Tok::Sym(Sym::Question) => Err(self.unsupported("unary lookup expressions", span)),
            Tok::Sym(Sym::LBracket) => Err(self.unsupported("array constructors", span)),
            ref t if Self::is_eqname(t) => self.name_primary(t.clone(), span),
            _ => Err(self.unexpected("an expression")),
        }
    }

    /// Primary expressions starting with a name: function calls, named
    /// function references, inline functions and map/array constructors.
    #[inline(never)]
    fn name_primary(&mut self, tok: Tok, span: Span) -> Result<Expr> {
        let next = self.peek_at(1).clone();
        if let Tok::Name(n) = &tok {
            if (n == "map" || n == "array") && next == Tok::Sym(Sym::LBrace) {
                return Err(self.unsupported("map and array constructors", span));
            }
            if n == "function" && next == Tok::Sym(Sym::LParen) {
                return Err(self.unsupported("inline function expressions", span));
            }
        }
        match next {
            Tok::Sym(Sym::Hash) => Err(self.unsupported("named function references", span)),
            Tok::Sym(Sym::LParen) => {
                if let Tok::Name(n) = &tok {
                    if RESERVED_FUNCTION_NAMES.contains(&n.as_str()) {
                        return Err(
                            Error::new("XPST0003", format!("'{n}' cannot be used as a function name")).with_span(span)
                        );
                    }
                }
                self.advance();
                let name = Box::new(self.resolve_name(&tok, NameKind::Function, span)?);
                // Re-position on the '(' for the argument list.
                let args = self.argument_list()?;
                Ok(Expr::new(ExprKind::FunctionCall { name, args }, span.to(self.last_span())))
            }
            _ => Err(self.unexpected("an expression")),
        }
    }
}

fn literal_too_large(text: &str, span: Span) -> Error {
    Error::new("FOAR0002", format!("numeric literal {text} exceeds implementation limits")).with_span(span)
}
