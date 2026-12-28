//! Expression productions from `Expr` down to `PrimaryExpr`.

use std::sync::Arc;

use nimloth_xdm::atomic::{ArithmeticOp, ComparisonOp};
use nimloth_xdm::{Decimal, Error, Integer, Result, Span};

use super::Parser;
use super::names::NameKind;
use crate::ast::{BinaryOp, Expr, ExprKind, KeySpecifier, Param};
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

/// So many operators of the same kind in a row are nested expressions. More of them do not nest deeper.
const NESTED_OPERATORS: usize = 32;

/// Operators in a row that belong together: those of one kind that can be grouped in any way, or
/// additions and subtractions, or multiplications and divisions.
#[derive(Default)]
struct Run {
    kind: Option<(BinaryOp, u8)>,
    length: usize,
    /// The operators after the first [`NESTED_OPERATORS`].
    rest: Vec<(BinaryOp, Expr)>,
}

impl Run {
    /// The kind of run that an operator belongs to, if it can be a long one.
    fn kind_of(op: BinaryOp, precedence: u8) -> Option<(BinaryOp, u8)> {
        match op {
            BinaryOp::Or | BinaryOp::And | BinaryOp::Concat | BinaryOp::Union => Some((op, precedence)),
            BinaryOp::Arithmetic(_) => Some((BinaryOp::Arithmetic(ArithmeticOp::Add), precedence)),
            _ => None,
        }
    }

    /// Goes on with an operator. The result is `lhs`, with the run before if that has ended.
    fn next(&mut self, op: BinaryOp, precedence: u8, lhs: Expr) -> Expr {
        let kind = Self::kind_of(op, precedence);
        if kind.is_some() && kind == self.kind {
            self.length += 1;
            return lhs;
        }
        let before = std::mem::replace(self, Self { kind, length: 1, rest: Vec::new() });
        before.end(lhs)
    }

    /// Whether the last operator does not nest any more.
    fn is_long(&self) -> bool {
        self.length > NESTED_OPERATORS
    }

    /// The expression for `lhs` and the rest of the run.
    fn end(self, lhs: Expr) -> Expr {
        let Some((last_op, last)) = self.rest.last() else { return lhs };
        let span = lhs.span.to(last.span);
        if !matches!(last_op, BinaryOp::Arithmetic(_)) {
            let op = *last_op;
            let operands = self.rest.into_iter().map(|(_, operand)| operand).collect();
            return match balanced(op, operands) {
                Some(rhs) => binary(op, lhs, rhs),
                None => lhs,
            };
        }
        let with_operator = |(op, operand)| match op {
            BinaryOp::Arithmetic(op) => Some((op, operand)),
            _ => None,
        };
        let rest = self.rest.into_iter().filter_map(with_operator).collect();
        Expr::new(ExprKind::Calculation { first: boxed(lhs), rest }, span)
    }
}

/// Combines the operands, whose grouping does not matter, as a tree that is as flat as possible. They are
/// still evaluated from left to right.
fn balanced(op: BinaryOp, mut operands: Vec<Expr>) -> Option<Expr> {
    while operands.len() > 1 {
        let mut pairs = Vec::with_capacity(operands.len().div_ceil(2));
        let mut left = operands.into_iter();
        while let Some(a) = left.next() {
            pairs.push(match left.next() {
                Some(b) => binary(op, a, b),
                None => a,
            });
        }
        operands = pairs;
    }
    operands.pop()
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
        let result = if self.query && self.at_query_expr() {
            self.query_expr()
        } else if self.at_keyword("for") && followed_by_var {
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

    pub(super) fn var_name(&mut self) -> Result<nimloth_xdm::QName> {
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
            let ty = self.type_declaration()?;
            self.expect_keyword("in")?;
            let input = self.expr_single()?;
            bindings.push((var, Self::checked(input, ty, true)));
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
        let lhs = self.typed_operand()?;
        // Most operands have no operator. What follows is not here, so that they need little stack.
        match self.binary_operator() {
            Some((_, precedence)) if precedence >= min_precedence => self.operators(lhs, min_precedence),
            _ => Ok(lhs),
        }
    }

    /// The operators after the first operand, and the other operands.
    #[inline(never)]
    fn operators(&mut self, mut lhs: Expr, min_precedence: u8) -> Result<Expr> {
        let mut grown = 0;
        let mut run = Run::default();
        while let Some((op, precedence)) = self.binary_operator() {
            if precedence < min_precedence {
                break;
            }
            self.advance();
            let rhs = self.operator_expr(precedence + 1)?;
            lhs = run.next(op, precedence, lhs);
            if run.is_long() {
                self.budget.spend(1)?;
                run.rest.push((op, rhs));
                continue;
            }
            lhs = binary(op, lhs, rhs);
            self.enter()?;
            grown += 1;
            let non_associative = precedence == COMPARISON || precedence == RANGE;
            if non_associative && self.binary_operator().is_some_and(|(_, p)| p == precedence) {
                return Err(self.unexpected("an operator that is not a comparison or 'to'"));
            }
        }
        self.depth -= grown;
        Ok(run.end(lhs))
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
        let start = self.span();
        let mut grown = 0;
        let is_signed = self.at_sym(Sym::Minus) || self.at_sym(Sym::Plus);
        let signs = if is_signed { self.signs(&mut grown)? } else { Vec::new() };
        // ValueExpr ::= ValidateExpr | ExtensionExpr | SimpleMapExpr
        let is_value = self.query && self.at_value_expr();
        let mut expr = if is_value { self.value_expr()? } else { self.path_expr()? };
        if !is_value && self.at_sym(Sym::Bang) {
            expr = self.simple_maps(expr, &mut grown)?;
        }
        if is_signed {
            expr = Self::with_signs(signs, expr, start);
        }
        if self.at_sym(Sym::Arrow) {
            expr = self.arrows(expr, &mut grown)?;
        }
        let expr = self.type_operators(expr)?;
        self.depth -= grown;
        Ok(expr)
    }

    // These are functions of their own to keep the frame of `typed_operand` small. `grown` counts the
    // levels that the expression got.
    /// UnaryExpr ::= ("-" | "+")* ValueExpr
    #[inline(never)]
    fn signs(&mut self, grown: &mut usize) -> Result<Vec<bool>> {
        let mut signs = Vec::new();
        loop {
            if self.eat_sym(Sym::Minus) {
                signs.push(true);
            } else if self.eat_sym(Sym::Plus) {
                signs.push(false);
            } else {
                return Ok(signs);
            }
            self.enter()?;
            *grown += 1;
        }
    }

    #[inline(never)]
    fn with_signs(signs: Vec<bool>, mut expr: Expr, start: Span) -> Expr {
        for negate in signs.into_iter().rev() {
            let span = start.to(expr.span);
            expr = Expr::new(ExprKind::Unary { negate, operand: boxed(expr) }, span);
        }
        expr
    }

    /// SimpleMapExpr ::= PathExpr ("!" PathExpr)*
    #[inline(never)]
    fn simple_maps(&mut self, mut expr: Expr, grown: &mut usize) -> Result<Expr> {
        while self.eat_sym(Sym::Bang) {
            let rhs = self.path_expr()?;
            let span = expr.span.to(rhs.span);
            expr = Expr::new(ExprKind::SimpleMap { lhs: boxed(expr), rhs: boxed(rhs) }, span);
            self.enter()?;
            *grown += 1;
        }
        Ok(expr)
    }

    /// ArrowExpr: `E => f(a, b)` is rewritten to `f(E, a, b)`.
    #[inline(never)]
    fn arrows(&mut self, mut expr: Expr, grown: &mut usize) -> Result<Expr> {
        while self.at_sym(Sym::Arrow) {
            self.advance();
            let start = expr.span;
            // ArrowFunctionSpecifier ::= EQName | VarRef | ParenthesizedExpr
            let at = self.span();
            let function = if Self::is_eqname(self.peek()) {
                Ok(Box::new(self.eqname(NameKind::Function)?))
            } else if self.at_sym(Sym::Dollar) || self.at_sym(Sym::LParen) {
                Err(boxed(self.primary_expr()?))
            } else {
                return Err(self.unexpected("a function name, variable or parenthesized expression after '=>'"));
            };
            let mut args = vec![Some(expr)];
            args.extend(self.argument_list()?);
            let span = start.to(self.last_span());
            expr = match function {
                Ok(name) => Self::static_call(name, args, at.to(self.last_span()), span),
                Err(function) => Expr::new(ExprKind::DynamicCall { function, args }, span),
            };
            self.enter()?;
            *grown += 1;
        }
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

    /// `ArgumentList ::= "(" (Argument ("," Argument)*)? ")"`; `?`
    /// placeholders (partial function application) are returned as `None`.
    pub(super) fn argument_list(&mut self) -> Result<Vec<Option<Expr>>> {
        self.expect_sym(Sym::LParen)?;
        let mut args = Vec::new();
        if self.eat_sym(Sym::RParen) {
            return Ok(args);
        }
        loop {
            if self.at_sym(Sym::Question) && matches!(self.peek_at(1), Tok::Sym(Sym::Comma | Sym::RParen)) {
                self.advance();
                args.push(None);
            } else {
                args.push(Some(self.expr_single()?));
            }
            if self.eat_sym(Sym::RParen) {
                return Ok(args);
            }
            self.expect_sym(Sym::Comma)?;
        }
    }

    /// A static call: a partial application if any argument is `?`.
    fn static_call(name: Box<nimloth_xdm::QName>, args: Vec<Option<Expr>>, at: Span, span: Span) -> Expr {
        if args.iter().all(Option::is_some) {
            let args = args.into_iter().flatten().collect();
            Expr::new(ExprKind::FunctionCall { name, args, at }, span)
        } else {
            Expr::new(ExprKind::PartialCall { name, args, at }, span)
        }
    }

    /// A postfix dynamic call `(args)` or lookup `?key` applied to `expr`.
    #[inline(never)]
    fn call_or_lookup(&mut self, expr: Expr) -> Result<Expr> {
        if self.at_sym(Sym::LParen) {
            let args = self.argument_list()?;
            let span = expr.span.to(self.last_span());
            return Ok(Expr::new(ExprKind::DynamicCall { function: boxed(expr), args }, span));
        }
        self.advance();
        let key = self.key_specifier()?;
        let span = expr.span.to(self.last_span());
        Ok(Expr::new(ExprKind::Lookup { base: Some(boxed(expr)), key }, span))
    }

    /// A unary lookup `?key` or a square array constructor `[...]`.
    #[inline(never)]
    fn lookup_or_array(&mut self, span: Span) -> Result<Expr> {
        if self.eat_sym(Sym::Question) {
            let key = self.key_specifier()?;
            return Ok(Expr::new(ExprKind::Lookup { base: None, key }, span.to(self.last_span())));
        }
        self.expect_sym(Sym::LBracket)?;
        let mut members = Vec::new();
        if !self.at_sym(Sym::RBracket) {
            loop {
                members.push(self.expr_single()?);
                if !self.eat_sym(Sym::Comma) {
                    break;
                }
            }
        }
        self.expect_sym(Sym::RBracket)?;
        Ok(Expr::new(ExprKind::SquareArray(members), span.to(self.last_span())))
    }

    /// `KeySpecifier ::= NCName | IntegerLiteral | ParenthesizedExpr | "*"`
    fn key_specifier(&mut self) -> Result<KeySpecifier> {
        let span = self.span();
        match self.peek().clone() {
            Tok::Name(n) => {
                self.advance();
                Ok(KeySpecifier::Name(Arc::from(n)))
            }
            Tok::Integer(text) => {
                self.advance();
                let value = Integer::parse(&text).map_err(|_| literal_too_large(&text, span))?;
                Ok(KeySpecifier::Integer(value))
            }
            Tok::Sym(Sym::Star) => {
                self.advance();
                Ok(KeySpecifier::Wildcard)
            }
            Tok::Sym(Sym::LParen) => {
                self.advance();
                let expr = if self.at_sym(Sym::RParen) {
                    Expr::new(ExprKind::Sequence(Vec::new()), span)
                } else {
                    self.expr()?
                };
                self.expect_sym(Sym::RParen)?;
                Ok(KeySpecifier::Expr(boxed(expr)))
            }
            _ => Err(self.unexpected("a lookup key (NCName, integer, parenthesized expression or *)")),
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
            } else if self.at_sym(Sym::LParen) || self.at_sym(Sym::Question) {
                expr = self.call_or_lookup(expr)?;
                self.enter()?;
                grown += 1;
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
            Tok::Sym(Sym::Question) | Tok::Sym(Sym::LBracket) => self.lookup_or_array(span),
            Tok::Sym(Sym::Lt) if self.query => self.direct_constructor(),
            Tok::Sym(Sym::StringStart) if self.query => self.string_constructor(),
            Tok::Sym(Sym::Percent) if self.query => {
                let annotations = self.annotations()?;
                if !self.at_keyword("function") {
                    return Err(self.unexpected("'function'"));
                }
                if let Some((name, span)) = annotations.iter().find(|(name, _)| Self::is_visibility(name)) {
                    let message = format!("an inline function cannot be %{}", name.local_name());
                    return Err(Error::new("XQST0125", message).with_span(*span));
                }
                self.inline_function(span)
            }
            Tok::Name(_) if self.query && self.at_constructor() => self.computed_constructor(),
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
            if n == "map" && next == Tok::Sym(Sym::LBrace) {
                return self.map_constructor(span);
            }
            if n == "array" && next == Tok::Sym(Sym::LBrace) {
                self.advance();
                self.advance();
                let body = if self.at_sym(Sym::RBrace) {
                    Expr::new(ExprKind::Sequence(Vec::new()), span)
                } else {
                    self.expr()?
                };
                self.expect_sym(Sym::RBrace)?;
                return Ok(Expr::new(ExprKind::CurlyArray(boxed(body)), span.to(self.last_span())));
            }
            if n == "function" && next == Tok::Sym(Sym::LParen) {
                return self.inline_function(span);
            }
        }
        match next {
            Tok::Sym(Sym::Hash) => {
                if let Tok::Name(n) = &tok {
                    if RESERVED_FUNCTION_NAMES.contains(&n.as_str()) {
                        return Err(
                            Error::new("XPST0003", format!("'{n}' cannot be used as a function name")).with_span(span)
                        );
                    }
                }
                self.advance();
                self.advance();
                let name = Box::new(self.resolve_name(&tok, NameKind::Function, span)?);
                let arity = match self.peek().clone() {
                    Tok::Integer(text) => {
                        self.advance();
                        text.parse::<usize>().map_err(|_| literal_too_large(&text, span))?
                    }
                    _ => return Err(self.unexpected("an arity after '#'")),
                };
                Ok(Expr::new(ExprKind::NamedFunctionRef { name, arity }, span.to(self.last_span())))
            }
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
                let args = self.argument_list()?;
                let span = span.to(self.last_span());
                Ok(Self::static_call(name, args, span, span))
            }
            _ => Err(self.unexpected("an expression")),
        }
    }

    /// `MapConstructor ::= "map" "{" (MapConstructorEntry ("," MapConstructorEntry)*)? "}"`
    #[inline(never)]
    fn map_constructor(&mut self, span: Span) -> Result<Expr> {
        self.advance();
        self.advance();
        let mut entries = Vec::new();
        if !self.at_sym(Sym::RBrace) {
            loop {
                let key = self.expr_single()?;
                self.expect_sym(Sym::Colon)?;
                let value = self.expr_single()?;
                entries.push((key, value));
                if !self.eat_sym(Sym::Comma) {
                    break;
                }
            }
        }
        self.expect_sym(Sym::RBrace)?;
        Ok(Expr::new(ExprKind::MapConstructor(entries), span.to(self.last_span())))
    }

    /// `InlineFunctionExpr ::= "function" "(" ParamList? ")" ("as" SequenceType)? FunctionBody`
    #[inline(never)]
    fn inline_function(&mut self, span: Span) -> Result<Expr> {
        self.advance();
        let params = self.parameters()?;
        let result = if self.eat_keyword_as() { Some(Box::new(self.sequence_type()?)) } else { None };
        let body = self.enclosed_expr()?;
        Ok(Expr::new(ExprKind::InlineFunction { params, result, body: boxed(body) }, span.to(self.last_span())))
    }

    /// `EnclosedExpr ::= "{" Expr? "}"`
    pub(super) fn enclosed_expr(&mut self) -> Result<Expr> {
        self.expect_sym(Sym::LBrace)?;
        let body = if self.at_sym(Sym::RBrace) {
            Expr::new(ExprKind::Sequence(Vec::new()), self.span())
        } else {
            self.expr()?
        };
        self.expect_sym(Sym::RBrace)?;
        Ok(body)
    }

    /// `"(" ParamList? ")"`
    pub(super) fn parameters(&mut self) -> Result<Vec<Param>> {
        self.expect_sym(Sym::LParen)?;
        let mut params = Vec::new();
        if !self.at_sym(Sym::RParen) {
            loop {
                self.expect_sym(Sym::Dollar)?;
                let name = self.eqname(NameKind::None)?;
                let ty = if self.eat_keyword_as() { Some(self.sequence_type()?) } else { None };
                if params.iter().any(|p: &Param| p.name == name) {
                    return Err(
                        Error::new("XQST0039", format!("duplicate parameter name ${name}")).with_span(self.last_span())
                    );
                }
                params.push(Param { name, ty });
                if !self.eat_sym(Sym::Comma) {
                    break;
                }
            }
        }
        self.expect_sym(Sym::RParen)?;
        Ok(params)
    }

    pub(super) fn eat_keyword_as(&mut self) -> bool {
        if self.at_keyword("as") {
            self.advance();
            true
        } else {
            false
        }
    }
}

fn literal_too_large(text: &str, span: Span) -> Error {
    Error::new("FOAR0002", format!("numeric literal {text} exceeds implementation limits")).with_span(span)
}
