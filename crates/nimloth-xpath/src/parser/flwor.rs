//! FLWOR expressions, `switch`, `typeswitch` and `try` (XQuery 3.1 §3.12,
//! §3.15, §3.17, §3.18).

use std::sync::Arc;

use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{Error, QName, Result, Span};

use super::Parser;
use super::construct::query;
use crate::ast::query::{Clause, GroupingKey, OrderKey, QueryExpr, TypeCase, Window, WindowCondition};
use crate::ast::{Expr, ExprKind, NodeTest};
use crate::lexer::{Sym, Tok};

fn empty_sequence(span: Span) -> Expr {
    Expr::new(ExprKind::Sequence(Vec::new()), span)
}

impl Parser<'_> {
    /// Whether an expression that only XQuery has starts here.
    pub(super) fn at_query_expr(&self) -> bool {
        let Tok::Name(name) = self.peek() else { return false };
        match name.as_str() {
            "for" => self.at_clause(),
            "let" => *self.peek_at(1) == Tok::Sym(Sym::Dollar),
            "switch" | "typeswitch" => *self.peek_at(1) == Tok::Sym(Sym::LParen),
            "try" => *self.peek_at(1) == Tok::Sym(Sym::LBrace),
            _ => false,
        }
    }

    /// `expr`, whose value must have a type.
    pub(super) fn checked(expr: Expr, ty: Option<SequenceType>, each: bool) -> Expr {
        match ty {
            Some(ty) => {
                let span = expr.span;
                query(QueryExpr::Checked { expr, ty, each }, span)
            }
            None => expr,
        }
    }

    /// `TypeDeclaration ::= "as" SequenceType`, only in XQuery.
    pub(super) fn type_declaration(&mut self) -> Result<Option<SequenceType>> {
        if self.query && self.eat_keyword_as() { self.sequence_type().map(Some) } else { Ok(None) }
    }

    #[inline(never)]
    pub(super) fn query_expr(&mut self) -> Result<Expr> {
        match self.peek() {
            Tok::Name(n) if n == "switch" => self.switch_expr(),
            Tok::Name(n) if n == "typeswitch" => self.typeswitch_expr(),
            Tok::Name(n) if n == "try" => self.try_expr(),
            _ => self.flwor_expr(),
        }
    }

    /// Whether a `for`, `let` or window clause starts here.
    fn at_clause(&self) -> bool {
        let dollar = |tok: &Tok| *tok == Tok::Sym(Sym::Dollar);
        match self.peek() {
            Tok::Name(n) if n == "let" => dollar(self.peek_at(1)),
            Tok::Name(n) if n == "for" => {
                let sort = matches!(self.peek_at(1), Tok::Name(n) if n == "tumbling" || n == "sliding");
                dollar(self.peek_at(1)) || (sort && matches!(self.peek_at(2), Tok::Name(n) if n == "window"))
            }
            _ => false,
        }
    }

    fn eat_keyword(&mut self, keyword: &str) -> bool {
        let found = self.at_keyword(keyword);
        if found {
            self.advance();
        }
        found
    }

    /// `FLWORExpr ::= InitialClause IntermediateClause* ReturnClause`
    #[inline(never)]
    fn flwor_expr(&mut self) -> Result<Expr> {
        let start = self.span();
        let mut clauses = Vec::new();
        // Whether nested `for`, `let` and `if` mean the same.
        let mut simple = true;
        loop {
            self.budget.spend(1)?;
            let keyword = match self.peek() {
                Tok::Name(n) => n.clone(),
                _ => return Err(self.unexpected("a clause or 'return'")),
            };
            match keyword.as_str() {
                "for" | "let" if self.at_clause() => simple &= self.binding_clause(&keyword, &mut clauses)?,
                "where" => {
                    self.advance();
                    clauses.push(Clause::Where(self.expr_single()?));
                }
                "group" => {
                    self.advance();
                    self.expect_keyword("by")?;
                    clauses.push(self.group_by()?);
                    simple = false;
                }
                "order" | "stable" => {
                    if self.eat_keyword("stable") && !self.at_keyword("order") {
                        return Err(self.unexpected("'order'"));
                    }
                    self.advance();
                    self.expect_keyword("by")?;
                    clauses.push(self.order_by()?);
                    simple = false;
                }
                "count" => {
                    self.advance();
                    clauses.push(Clause::Count(self.var_name()?));
                    simple = false;
                }
                _ => break,
            }
        }
        self.expect_keyword("return")?;
        let body = self.expr_single()?;
        let span = start.to(body.span);
        if !simple || clauses.len() > 32 {
            return Ok(query(QueryExpr::Flwor { clauses, body }, span));
        }
        Ok(clauses.into_iter().rev().fold(body, |body, clause| {
            let body = Box::new(body);
            let kind = match clause {
                Clause::For { var, input, .. } => ExprKind::For { var: Box::new(var), input: Box::new(input), body },
                Clause::Let { var, value } => ExprKind::Let { var: Box::new(var), value: Box::new(value), body },
                Clause::Where(condition) => ExprKind::If {
                    else_branch: Box::new(empty_sequence(condition.span)),
                    condition: Box::new(condition),
                    then_branch: body,
                },
                // Not among simple clauses.
                _ => return *body,
            };
            Expr::new(kind, span)
        }))
    }

    /// A `for`, `let` or window clause. Returns whether its bindings are
    /// simple ones.
    #[inline(never)]
    fn binding_clause(&mut self, keyword: &str, clauses: &mut Vec<Clause>) -> Result<bool> {
        self.advance();
        if matches!(self.peek(), Tok::Name(_)) {
            clauses.push(self.window_clause()?);
            return Ok(false);
        }
        let mut simple = true;
        loop {
            let var = self.var_name()?;
            let ty = self.type_declaration()?;
            if keyword == "let" {
                self.expect_sym(Sym::Assign)?;
                let value = Self::checked(self.expr_single()?, ty, false);
                clauses.push(Clause::Let { var, value });
            } else {
                let allow_empty = self.eat_keyword("allowing");
                if allow_empty {
                    self.expect_keyword("empty")?;
                }
                let position = self.optional_variable("at")?;
                if position.as_ref() == Some(&var) {
                    let message = format!("the clause binds ${var} twice");
                    return Err(Error::new("XQST0089", message).with_span(self.last_span()));
                }
                self.expect_keyword("in")?;
                let input = self.expr_single()?;
                let (input, ty) = if allow_empty { (input, ty) } else { (Self::checked(input, ty, true), None) };
                simple &= !allow_empty && position.is_none();
                clauses.push(Clause::For { var, ty, allow_empty, position, input });
            }
            if !self.eat_sym(Sym::Comma) {
                return Ok(simple);
            }
        }
    }

    /// A variable after a keyword, if it is there.
    fn optional_variable(&mut self, keyword: &str) -> Result<Option<QName>> {
        if self.eat_keyword(keyword) { self.var_name().map(Some) } else { Ok(None) }
    }

    /// `WindowClause`, from after `for` on.
    #[inline(never)]
    fn window_clause(&mut self) -> Result<Clause> {
        let start = self.span();
        let sliding = self.at_keyword("sliding");
        self.advance();
        self.expect_keyword("window")?;
        let var = self.var_name()?;
        let ty = self.type_declaration()?;
        self.expect_keyword("in")?;
        let input = self.expr_single()?;
        self.expect_keyword("start")?;
        let start_condition = self.window_condition()?;
        let only_end = self.at_keyword("only");
        if only_end {
            self.advance();
        }
        let end = if only_end || sliding || self.at_keyword("end") {
            self.expect_keyword("end")?;
            Some(self.window_condition()?)
        } else {
            None
        };
        let mut names = vec![&var];
        for condition in std::iter::once(&start_condition).chain(&end) {
            let all = [&condition.current, &condition.position, &condition.previous, &condition.next];
            names.extend(all.into_iter().flatten());
        }
        if let Some((_, name)) = names.iter().enumerate().find(|(i, name)| names[..*i].contains(name)) {
            let message = format!("the window clause binds ${name} twice");
            return Err(Error::new("XQST0103", message).with_span(start));
        }
        Ok(Clause::Window(Box::new(Window { sliding, var, ty, input, start: start_condition, end, only_end })))
    }

    /// `WindowVars "when" ExprSingle`
    fn window_condition(&mut self) -> Result<WindowCondition> {
        let current = if self.at_sym(Sym::Dollar) { Some(self.var_name()?) } else { None };
        let position = self.optional_variable("at")?;
        let previous = self.optional_variable("previous")?;
        let next = self.optional_variable("next")?;
        self.expect_keyword("when")?;
        Ok(WindowCondition { current, position, previous, next, when: self.expr_single()? })
    }

    /// `"collation" URILiteral`, if it is there. The collation must exist.
    fn optional_collation(&mut self) -> Result<Option<Arc<str>>> {
        if !self.eat_keyword("collation") {
            return Ok(None);
        }
        let uri = self.uri_literal()?;
        if self.context.collation(&uri).is_err() {
            let message = format!("the collation '{uri}' is unknown");
            return Err(Error::new("XQST0076", message).with_span(self.last_span()));
        }
        Ok(Some(Arc::from(uri)))
    }

    #[inline(never)]
    fn group_by(&mut self) -> Result<Clause> {
        let mut keys = Vec::new();
        loop {
            let var = self.var_name()?;
            let ty = self.type_declaration()?;
            let value = if ty.is_some() || self.at_sym(Sym::Assign) {
                self.expect_sym(Sym::Assign)?;
                Some(self.expr_single()?)
            } else {
                None
            };
            keys.push(GroupingKey { var, ty, value, collation: self.optional_collation()? });
            if !self.eat_sym(Sym::Comma) {
                return Ok(Clause::GroupBy(keys));
            }
        }
    }

    #[inline(never)]
    fn order_by(&mut self) -> Result<Clause> {
        let mut keys = Vec::new();
        loop {
            let value = self.expr_single()?;
            let descending = self.at_keyword("descending");
            if descending || self.at_keyword("ascending") {
                self.advance();
            }
            let mut empty_greatest = self.context.settings().empty_greatest;
            if self.eat_keyword("empty") {
                empty_greatest = self.eat_keyword("greatest");
                if !empty_greatest {
                    self.expect_keyword("least")?;
                }
            }
            keys.push(OrderKey { value, descending, empty_greatest, collation: self.optional_collation()? });
            if !self.eat_sym(Sym::Comma) {
                return Ok(Clause::OrderBy(keys));
            }
        }
    }

    #[inline(never)]
    fn switch_expr(&mut self) -> Result<Expr> {
        let start = self.advance().span;
        self.expect_sym(Sym::LParen)?;
        let operand = self.expr()?;
        self.expect_sym(Sym::RParen)?;
        let mut cases = Vec::new();
        loop {
            let mut operands = Vec::new();
            while self.eat_keyword("case") {
                operands.push(self.expr_single()?);
            }
            if operands.is_empty() {
                break;
            }
            self.expect_keyword("return")?;
            cases.push((operands, self.expr_single()?));
        }
        if cases.is_empty() {
            return Err(self.unexpected("'case'"));
        }
        self.expect_keyword("default")?;
        self.expect_keyword("return")?;
        let default = self.expr_single()?;
        let span = start.to(default.span);
        Ok(query(QueryExpr::Switch { operand, cases, default }, span))
    }

    #[inline(never)]
    fn typeswitch_expr(&mut self) -> Result<Expr> {
        let start = self.advance().span;
        self.expect_sym(Sym::LParen)?;
        let operand = self.expr()?;
        self.expect_sym(Sym::RParen)?;
        let mut cases = Vec::new();
        while self.eat_keyword("case") {
            let var = if self.at_sym(Sym::Dollar) {
                let name = self.var_name()?;
                self.expect_keyword("as")?;
                Some(name)
            } else {
                None
            };
            let mut types = vec![self.sequence_type()?];
            while self.eat_sym(Sym::Pipe) {
                types.push(self.sequence_type()?);
            }
            self.expect_keyword("return")?;
            cases.push(TypeCase { var, types: Some(types), body: self.expr_single()? });
        }
        if cases.is_empty() {
            return Err(self.unexpected("'case'"));
        }
        self.expect_keyword("default")?;
        let var = if self.at_sym(Sym::Dollar) { Some(self.var_name()?) } else { None };
        self.expect_keyword("return")?;
        cases.push(TypeCase { var, types: None, body: self.expr_single()? });
        Ok(query(QueryExpr::Typeswitch { operand, cases }, start.to(self.last_span())))
    }

    #[inline(never)]
    fn try_expr(&mut self) -> Result<Expr> {
        let start = self.advance().span;
        let body = self.enclosed_expr()?;
        let mut catches = Vec::new();
        while self.eat_keyword("catch") {
            let mut names = Vec::new();
            loop {
                names.push(self.error_name()?);
                if !self.eat_sym(Sym::Pipe) {
                    break;
                }
            }
            catches.push((names, self.enclosed_expr()?));
        }
        if catches.is_empty() {
            return Err(self.unexpected("'catch'"));
        }
        Ok(query(QueryExpr::Try { body, catches }, start.to(self.last_span())))
    }

    /// A name test for the code of an error.
    fn error_name(&mut self) -> Result<NodeTest> {
        let span = self.span();
        match self.node_test(nimloth_xdm::NodeKind::Attribute)? {
            NodeTest::Kind(_) => Err(Error::new("XPST0003", "expected the name of an error").with_span(span)),
            test => Ok(test),
        }
    }
}
