//! Path expressions, steps and node tests (XPath 3.1 §3.3).

use std::sync::Arc;

use nimloth_xdm::node::Axis;
use nimloth_xdm::types::KindTest;
use nimloth_xdm::{Error, NodeKind, Result, Span};

use super::Parser;
use super::names::NameKind;
use crate::ast::{Expr, ExprKind, NodeTest};
use crate::lexer::{Sym, Tok};

/// Names that introduce a kind test when followed by `(`.
pub(super) const KIND_TEST_NAMES: &[&str] = &[
    "node",
    "text",
    "comment",
    "namespace-node",
    "processing-instruction",
    "document-node",
    "element",
    "attribute",
    "schema-element",
    "schema-attribute",
];

fn axis_from_name(name: &str) -> Option<Axis> {
    Some(match name {
        "child" => Axis::Child,
        "descendant" => Axis::Descendant,
        "attribute" => Axis::Attribute,
        "namespace" => Axis::Namespace,
        "self" => Axis::SelfAxis,
        "descendant-or-self" => Axis::DescendantOrSelf,
        "following-sibling" => Axis::FollowingSibling,
        "following" => Axis::Following,
        "parent" => Axis::Parent,
        "ancestor" => Axis::Ancestor,
        "preceding-sibling" => Axis::PrecedingSibling,
        "preceding" => Axis::Preceding,
        "ancestor-or-self" => Axis::AncestorOrSelf,
        _ => return None,
    })
}

fn path(lhs: Expr, rhs: Expr) -> Expr {
    let span = lhs.span.to(rhs.span);
    Expr::new(ExprKind::Path { lhs: Box::new(lhs), rhs: Box::new(rhs) }, span)
}

/// `descendant-or-self::node()`, the expansion of `//`.
fn descendant_or_self(span: Span) -> Expr {
    Expr::new(
        ExprKind::Step {
            axis: Axis::DescendantOrSelf,
            test: Box::new(NodeTest::Kind(KindTest::AnyNode)),
            predicates: Vec::new(),
        },
        span,
    )
}

impl Parser<'_> {
    /// `PathExpr ::= ("/" RelativePathExpr?) | ("//" RelativePathExpr) | RelativePathExpr`
    pub(super) fn path_expr(&mut self) -> Result<Expr> {
        let span = self.span();
        if self.eat_sym(Sym::Slash) {
            let root = Expr::new(ExprKind::Root, span);
            // The leading-lone-slash rule (§A.2.1.1): "/" followed by a
            // token that can start a relative path is parsed as a path.
            if self.starts_relative_path() {
                let first = self.step_expr()?;
                return self.relative_path_from(path(root, first));
            }
            return Ok(root);
        }
        if self.eat_sym(Sym::SlashSlash) {
            let root = Expr::new(ExprKind::Root, span);
            let first = self.step_expr()?;
            return self.relative_path_from(path(path(root, descendant_or_self(span)), first));
        }
        let first = self.step_expr()?;
        self.relative_path_from(first)
    }

    fn relative_path_from(&mut self, mut lhs: Expr) -> Result<Expr> {
        let mut grown = 0;
        loop {
            let span = self.span();
            if self.eat_sym(Sym::Slash) {
                let rhs = self.step_expr()?;
                lhs = path(lhs, rhs);
            } else if self.eat_sym(Sym::SlashSlash) {
                let rhs = self.step_expr()?;
                lhs = path(path(lhs, descendant_or_self(span)), rhs);
                self.enter()?;
                grown += 1;
            } else {
                self.depth -= grown;
                return Ok(lhs);
            }
            self.enter()?;
            grown += 1;
        }
    }

    fn starts_relative_path(&self) -> bool {
        match self.peek() {
            Tok::Name(_)
            | Tok::PrefixedName(..)
            | Tok::UriName(..)
            | Tok::PrefixWildcard(_)
            | Tok::LocalWildcard(_)
            | Tok::UriWildcard(_)
            | Tok::Integer(_)
            | Tok::Decimal(_)
            | Tok::Double(_)
            | Tok::String(_) => true,
            Tok::Sym(s) => {
                matches!(
                    s,
                    Sym::Star
                        | Sym::At
                        | Sym::Dot
                        | Sym::DotDot
                        | Sym::Dollar
                        | Sym::LParen
                        | Sym::Question
                        | Sym::LBracket
                ) || self.query && matches!(s, Sym::Lt | Sym::Percent | Sym::StringStart)
            }
            Tok::Eof | Tok::Invalid => false,
        }
    }

    /// `StepExpr ::= PostfixExpr | AxisStep`
    fn step_expr(&mut self) -> Result<Expr> {
        let start = self.span();
        match self.peek().clone() {
            Tok::Sym(Sym::At) => {
                self.advance();
                let test = self.node_test(NodeKind::Attribute)?;
                self.finish_step(Axis::Attribute, test, start)
            }
            Tok::Sym(Sym::DotDot) => {
                self.advance();
                self.finish_step(Axis::Parent, NodeTest::Kind(KindTest::AnyNode), start)
            }
            Tok::Name(axis_name) if matches!(self.peek_at(1), Tok::Sym(Sym::ColonColon)) => {
                let axis = axis_from_name(&axis_name)
                    .ok_or_else(|| Error::new("XPST0003", format!("unknown axis '{axis_name}'")).with_span(start))?;
                if axis == Axis::Namespace && self.query {
                    return Err(Error::new("XPST0003", "XQuery has no namespace axis").with_span(start));
                }
                self.advance();
                self.advance();
                let test = self.node_test(axis.principal_node_kind())?;
                self.finish_step(axis, test, start)
            }
            Tok::Sym(Sym::Star) | Tok::PrefixWildcard(_) | Tok::LocalWildcard(_) | Tok::UriWildcard(_) => {
                let test = self.node_test(NodeKind::Element)?;
                self.finish_step(Axis::Child, test, start)
            }
            ref t if Self::is_eqname(t) => {
                if self.query && self.at_constructor() {
                    return self.postfix_expr();
                }
                let next = self.peek_at(1).clone();
                let is_kind_test =
                    matches!(t, Tok::Name(n) if KIND_TEST_NAMES.contains(&n.as_str())) && next == Tok::Sym(Sym::LParen);
                let is_constructor =
                    matches!(t, Tok::Name(n) if n == "map" || n == "array") && next == Tok::Sym(Sym::LBrace);
                if is_kind_test {
                    let test = self.kind_test()?;
                    let axis = match &test {
                        KindTest::Attribute(_) | KindTest::SchemaAttribute(_) => Axis::Attribute,
                        KindTest::NamespaceNode if self.query => {
                            return Err(Error::new("XQST0134", "XQuery has no namespace axis").with_span(start));
                        }
                        KindTest::NamespaceNode => Axis::Namespace,
                        _ => Axis::Child,
                    };
                    self.finish_step(axis, NodeTest::Kind(test), start)
                } else if matches!(next, Tok::Sym(Sym::LParen | Sym::Hash)) || is_constructor {
                    self.postfix_expr()
                } else {
                    let test = self.node_test(NodeKind::Element)?;
                    self.finish_step(Axis::Child, test, start)
                }
            }
            _ => self.postfix_expr(),
        }
    }

    #[inline(never)]
    fn finish_step(&mut self, axis: Axis, test: NodeTest, start: Span) -> Result<Expr> {
        let mut predicates = Vec::new();
        while self.at_sym(Sym::LBracket) {
            predicates.push(self.predicate()?);
        }
        let span = start.to(self.last_span());
        Ok(Expr::new(ExprKind::Step { axis, test: Box::new(test), predicates }, span))
    }

    /// `NodeTest ::= KindTest | NameTest`; `principal` selects the default
    /// namespace rule for unprefixed names.
    #[inline(never)]
    pub(super) fn node_test(&mut self, principal: NodeKind) -> Result<NodeTest> {
        let span = self.span();
        match self.peek().clone() {
            Tok::Name(n)
                if KIND_TEST_NAMES.contains(&n.as_str()) && matches!(self.peek_at(1), Tok::Sym(Sym::LParen)) =>
            {
                Ok(NodeTest::Kind(self.kind_test()?))
            }
            Tok::Sym(Sym::Star) => {
                self.advance();
                Ok(NodeTest::AnyName)
            }
            Tok::PrefixWildcard(prefix) => {
                self.advance();
                let ns = self.resolve_prefix(&prefix, span)?;
                Ok(NodeTest::Namespace(Some(Arc::from(ns))))
            }
            Tok::LocalWildcard(local) => {
                self.advance();
                Ok(NodeTest::LocalName(Arc::from(local)))
            }
            Tok::UriWildcard(uri) => {
                if uri == nimloth_xdm::namespaces::XMLNS {
                    return Err(Error::new("XQST0070", "the xmlns namespace cannot be used in a name").with_span(span));
                }
                self.advance();
                Ok(NodeTest::Namespace(if uri.is_empty() { None } else { Some(Arc::from(uri)) }))
            }
            ref t if Self::is_eqname(t) => {
                let kind = if principal == NodeKind::Element { NameKind::Element } else { NameKind::None };
                Ok(NodeTest::Name(self.eqname(kind)?))
            }
            _ => Err(self.unexpected("a node test")),
        }
    }
}
