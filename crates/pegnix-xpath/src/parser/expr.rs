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
            self.or_expr()
        };
        self.leave();
        result
    }

    fn var_name(&mut self) -> Result<pegnix_xdm::QName> {
        self.expect_sym(Sym::Dollar)?;
        self.eqname(NameKind::None)
    }

    fn for_expr(&mut self) -> Result<Expr> {
        let start = self.expect_keyword("for")?;
        let mut bindings = Vec::new();
        loop {
            let var = self.var_name()?;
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

    fn let_expr(&mut self) -> Result<Expr> {
        let start = self.expect_keyword("let")?;
        let mut bindings = Vec::new();
        loop {
            let var = self.var_name()?;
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

    fn quantified_expr(&mut self) -> Result<Expr> {
        let every = self.at_keyword("every");
        let start = self.advance().span;
        let mut bindings = Vec::new();
        loop {
            let var = self.var_name()?;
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

    fn or_expr(&mut self) -> Result<Expr> {
        let mut lhs = self.and_expr()?;
        while self.eat_keyword("or") {
            let rhs = self.and_expr()?;
            lhs = binary(BinaryOp::Or, lhs, rhs);
        }
        Ok(lhs)
    }

    fn and_expr(&mut self) -> Result<Expr> {
        let mut lhs = self.comparison_expr()?;
        while self.eat_keyword("and") {
            let rhs = self.comparison_expr()?;
            lhs = binary(BinaryOp::And, lhs, rhs);
        }
        Ok(lhs)
    }

    fn comparison_operator(&self) -> Option<BinaryOp> {
        Some(match self.peek() {
            Tok::Sym(Sym::Eq) => BinaryOp::General(ComparisonOp::Eq),
            Tok::Sym(Sym::Ne) => BinaryOp::General(ComparisonOp::Ne),
            Tok::Sym(Sym::Lt) => BinaryOp::General(ComparisonOp::Lt),
            Tok::Sym(Sym::Le) => BinaryOp::General(ComparisonOp::Le),
            Tok::Sym(Sym::Gt) => BinaryOp::General(ComparisonOp::Gt),
            Tok::Sym(Sym::Ge) => BinaryOp::General(ComparisonOp::Ge),
            Tok::Sym(Sym::Precedes) => BinaryOp::Precedes,
            Tok::Sym(Sym::Follows) => BinaryOp::Follows,
            Tok::Name(n) => match n.as_str() {
                "eq" => BinaryOp::Value(ComparisonOp::Eq),
                "ne" => BinaryOp::Value(ComparisonOp::Ne),
                "lt" => BinaryOp::Value(ComparisonOp::Lt),
                "le" => BinaryOp::Value(ComparisonOp::Le),
                "gt" => BinaryOp::Value(ComparisonOp::Gt),
                "ge" => BinaryOp::Value(ComparisonOp::Ge),
                "is" => BinaryOp::Is,
                _ => return None,
            },
            _ => return None,
        })
    }

    /// Comparisons are non-associative: `a = b = c` is a syntax error.
    fn comparison_expr(&mut self) -> Result<Expr> {
        let lhs = self.string_concat_expr()?;
        match self.comparison_operator() {
            Some(op) => {
                self.advance();
                let rhs = self.string_concat_expr()?;
                if self.comparison_operator().is_some() {
                    return Err(self.unexpected("an operator other than a comparison"));
                }
                Ok(binary(op, lhs, rhs))
            }
            None => Ok(lhs),
        }
    }

    fn string_concat_expr(&mut self) -> Result<Expr> {
        let mut lhs = self.range_expr()?;
        while self.eat_sym(Sym::Concat) {
            let rhs = self.range_expr()?;
            lhs = binary(BinaryOp::Concat, lhs, rhs);
        }
        Ok(lhs)
    }

    fn range_expr(&mut self) -> Result<Expr> {
        let lhs = self.additive_expr()?;
        if self.eat_keyword("to") {
            let rhs = self.additive_expr()?;
            return Ok(binary(BinaryOp::Range, lhs, rhs));
        }
        Ok(lhs)
    }

    fn additive_expr(&mut self) -> Result<Expr> {
        let mut lhs = self.multiplicative_expr()?;
        loop {
            let op = if self.eat_sym(Sym::Plus) {
                ArithmeticOp::Add
            } else if self.eat_sym(Sym::Minus) {
                ArithmeticOp::Subtract
            } else {
                return Ok(lhs);
            };
            let rhs = self.multiplicative_expr()?;
            lhs = binary(BinaryOp::Arithmetic(op), lhs, rhs);
        }
    }

    fn multiplicative_expr(&mut self) -> Result<Expr> {
        let mut lhs = self.union_expr()?;
        loop {
            let op = if self.eat_sym(Sym::Star) {
                ArithmeticOp::Multiply
            } else if self.eat_keyword("div") {
                ArithmeticOp::Divide
            } else if self.eat_keyword("idiv") {
                ArithmeticOp::IntegerDivide
            } else if self.eat_keyword("mod") {
                ArithmeticOp::Modulo
            } else {
                return Ok(lhs);
            };
            let rhs = self.union_expr()?;
            lhs = binary(BinaryOp::Arithmetic(op), lhs, rhs);
        }
    }

    fn union_expr(&mut self) -> Result<Expr> {
        let mut lhs = self.intersect_except_expr()?;
        while self.eat_keyword("union") || self.eat_sym(Sym::Pipe) {
            let rhs = self.intersect_except_expr()?;
            lhs = binary(BinaryOp::Union, lhs, rhs);
        }
        Ok(lhs)
    }

    fn intersect_except_expr(&mut self) -> Result<Expr> {
        let mut lhs = self.instance_of_expr()?;
        loop {
            let op = if self.eat_keyword("intersect") {
                BinaryOp::Intersect
            } else if self.eat_keyword("except") {
                BinaryOp::Except
            } else {
                return Ok(lhs);
            };
            let rhs = self.instance_of_expr()?;
            lhs = binary(op, lhs, rhs);
        }
    }

    fn instance_of_expr(&mut self) -> Result<Expr> {
        let expr = self.treat_expr()?;
        if self.at_keyword("instance") && matches!(self.peek_at(1), Tok::Name(n) if n == "of") {
            self.advance();
            self.advance();
            let ty = self.sequence_type()?;
            let span = expr.span.to(self.last_span());
            return Ok(Expr::new(ExprKind::InstanceOf { expr: boxed(expr), ty }, span));
        }
        Ok(expr)
    }

    fn treat_expr(&mut self) -> Result<Expr> {
        let expr = self.castable_expr()?;
        if self.at_keyword("treat") && matches!(self.peek_at(1), Tok::Name(n) if n == "as") {
            self.advance();
            self.advance();
            let ty = self.sequence_type()?;
            let span = expr.span.to(self.last_span());
            return Ok(Expr::new(ExprKind::TreatAs { expr: boxed(expr), ty }, span));
        }
        Ok(expr)
    }

    fn castable_expr(&mut self) -> Result<Expr> {
        let expr = self.cast_expr()?;
        if self.at_keyword("castable") && matches!(self.peek_at(1), Tok::Name(n) if n == "as") {
            self.advance();
            self.advance();
            let (target, optional) = self.single_type()?;
            let span = expr.span.to(self.last_span());
            return Ok(Expr::new(ExprKind::CastableAs { expr: boxed(expr), target, optional }, span));
        }
        Ok(expr)
    }

    fn cast_expr(&mut self) -> Result<Expr> {
        let expr = self.arrow_expr()?;
        if self.at_keyword("cast") && matches!(self.peek_at(1), Tok::Name(n) if n == "as") {
            self.advance();
            self.advance();
            let (target, optional) = self.single_type()?;
            let span = expr.span.to(self.last_span());
            return Ok(Expr::new(ExprKind::CastAs { expr: boxed(expr), target, optional }, span));
        }
        Ok(expr)
    }

    /// `ArrowExpr ::= UnaryExpr ( "=>" ArrowFunctionSpecifier ArgumentList )*`
    ///
    /// `E => f(a, b)` is rewritten to `f(E, a, b)`.
    fn arrow_expr(&mut self) -> Result<Expr> {
        let mut expr = self.unary_expr()?;
        while self.at_sym(Sym::Arrow) {
            let arrow = self.advance().span;
            if !Self::is_eqname(self.peek()) {
                return Err(self.unsupported("dynamic arrow function specifiers", arrow.to(self.span())));
            }
            let name = self.eqname(NameKind::Function)?;
            let mut args = vec![expr];
            args.extend(self.argument_list()?);
            let span = args[0].span.to(self.last_span());
            expr = Expr::new(ExprKind::FunctionCall { name, args }, span);
        }
        Ok(expr)
    }

    fn unary_expr(&mut self) -> Result<Expr> {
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
        }
        let mut expr = self.simple_map_expr()?;
        for negate in signs.into_iter().rev() {
            let span = start.to(expr.span);
            expr = Expr::new(ExprKind::Unary { negate, operand: boxed(expr) }, span);
        }
        Ok(expr)
    }

    fn simple_map_expr(&mut self) -> Result<Expr> {
        let mut lhs = self.path_expr()?;
        while self.eat_sym(Sym::Bang) {
            let rhs = self.path_expr()?;
            let span = lhs.span.to(rhs.span);
            lhs = Expr::new(ExprKind::SimpleMap { lhs: boxed(lhs), rhs: boxed(rhs) }, span);
        }
        Ok(lhs)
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
        loop {
            if self.at_sym(Sym::LBracket) {
                let predicate = self.predicate()?;
                let span = expr.span.to(self.last_span());
                expr = Expr::new(ExprKind::Filter { base: boxed(expr), predicate: boxed(predicate) }, span);
            } else if self.at_sym(Sym::LParen) {
                return Err(self.unsupported("dynamic function calls", self.span()));
            } else if self.at_sym(Sym::Question) {
                return Err(self.unsupported("lookup expressions", self.span()));
            } else {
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
                let value = Decimal::parse(&text).map_err(|_| literal_too_large(&text, span))?;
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
                let name = self.resolve_name(&tok, NameKind::Function, span)?;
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
