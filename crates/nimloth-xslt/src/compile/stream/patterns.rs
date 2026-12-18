//! Classifying patterns (§19.8.10).

use nimloth_xdm::Result;
use nimloth_xdm::node::Axis;
use nimloth_xdm::types::KindTest;
use nimloth_xpath::ast::{BinaryOp, Expr, ExprKind, NodeTest};

use super::types::{Kinds, Type};
use super::{Analysis, Current, Env, Posture};
use crate::tree::Elem;

impl Analysis<'_, '_, '_> {
    /// Whether a pattern is motionless, and what it matches. `env` is that
    /// of the element with the pattern.
    pub(super) fn pattern(&mut self, elem: &Elem, source: &str, env: &Env) -> Result<(bool, Type)> {
        self.enter()?;
        let prepared = self.compiler.prepared(&elem.scope)?;
        // It was read without an error before.
        let ast = prepared.parse(source, self.compiler.shared.budget)?;
        // Nothing is known at first about the node that is matched.
        let ty: Type = Kinds::NODES.into();
        let mut env = env.focus(Posture::Striding, ty.clone());
        env.current = Some(Current { posture: Posture::Climbing, ty: ty.clone(), repeated: true, pattern: true });
        let before = std::mem::replace(&mut self.source, source.to_owned());
        let outer = std::mem::take(&mut self.known);
        let still = self.still_pattern(&ast, &env);
        self.known = outer;
        self.source = before;
        Ok(still?.map_or((false, ty), |kinds| (true, kinds.into())))
    }

    /// What a pattern matches if it is motionless.
    fn still_pattern(&mut self, ast: &Expr, env: &Env) -> Result<Option<Kinds>> {
        if self.mentions_streamed(ast)? {
            self.unstreamable(ast, Kinds::ANY, "refers to the parameter with streamed nodes");
            return Ok(None);
        }
        let mut base = ast;
        while let ExprKind::Filter { base: inner, .. } = &base.kind {
            base = inner;
        }
        if matches!(base.kind, ExprKind::ContextItem) {
            let mut filter = ast;
            while let ExprKind::Filter { base, predicate } = &filter.kind {
                if !self.still_predicate(predicate, Kinds::ANY, env)? {
                    return Ok(None);
                }
                filter = base;
            }
            return Ok(Some(Kinds::ANY));
        }
        self.still(ast, Kinds::NODES, true, env)
    }

    /// Whether a path is the same as a motionless pattern, so that one pass
    /// through the descendants finds its nodes (§19.8.8.8).
    pub(super) fn is_scanning(&mut self, path: &Expr, env: &Env) -> Result<bool> {
        let reason = self.reason.clone();
        let inner = env.repeated();
        let found = self.still(path, env.ty.kinds & Kinds::NODES, true, &inner)?;
        self.reason = reason;
        Ok(found.is_some() && !self.mentions_streamed(path)?)
    }

    /// The kinds of nodes that a pattern matches (§19.2) if these nodes are
    /// known at their start, and else `None`. `context` is what the pattern
    /// starts from; `first` tells whether it can start at a root.
    fn still(&mut self, expr: &Expr, context: Kinds, first: bool, env: &Env) -> Result<Option<Kinds>> {
        self.enter()?;
        match &expr.kind {
            ExprKind::Root => {
                let in_pattern = env.current.as_ref().is_some_and(|c| c.pattern);
                Ok((first && (in_pattern || context == Kinds::DOCUMENT)).then_some(Kinds::DOCUMENT))
            }
            ExprKind::Step { axis, test, predicates } => {
                let known = [
                    Axis::Child,
                    Axis::Descendant,
                    Axis::DescendantOrSelf,
                    Axis::SelfAxis,
                    Axis::Attribute,
                    Axis::Namespace,
                ];
                if !known.contains(axis) {
                    return Ok(None);
                }
                let kinds = match &**test {
                    NodeTest::Kind(KindTest::Document(_)) if first => context & Kinds::DOCUMENT,
                    test => context.step(*axis, test),
                };
                for predicate in predicates {
                    if !self.still_predicate(predicate, kinds, env)? {
                        return Ok(None);
                    }
                }
                Ok(Some(kinds))
            }
            // `.//a/b` is the same as `self::node()//a/b`, though it is no
            // pattern.
            ExprKind::Path { lhs, rhs } if first && matches!(lhs.kind, ExprKind::ContextItem) => {
                self.still(rhs, context, false, env)
            }
            ExprKind::Path { lhs, rhs } => match self.still(lhs, context, first, env)? {
                Some(context) => self.still(rhs, context, false, env),
                None => Ok(None),
            },
            ExprKind::Filter { base, predicate } => match self.still(base, context, first, env)? {
                Some(kinds) if self.still_predicate(predicate, kinds, env)? => Ok(Some(kinds)),
                _ => Ok(None),
            },
            ExprKind::Binary { op: op @ (BinaryOp::Union | BinaryOp::Intersect | BinaryOp::Except), lhs, rhs } => {
                let Some(a) = self.still(lhs, context, first, env)? else { return Ok(None) };
                let Some(b) = self.still(rhs, context, first, env)? else { return Ok(None) };
                Ok(Some(match op {
                    BinaryOp::Intersect => a & b,
                    BinaryOp::Except => a,
                    _ => a | b,
                }))
            }
            ExprKind::Sequence(all) => match all.as_slice() {
                [only] => self.still(only, context, first, env),
                _ => Ok(None),
            },
            _ => {
                self.unstreamable(expr, Kinds::ANY, "selects nodes in another way than by their ancestors");
                Ok(None)
            }
        }
    }

    /// Whether a predicate of a pattern is motionless and not positional.
    fn still_predicate(&mut self, predicate: &Expr, kinds: Kinds, env: &Env) -> Result<bool> {
        let mut env = env.focus(Posture::Striding, kinds.into());
        if let Some(current) = env.current.as_mut().filter(|c| c.pattern) {
            current.ty = kinds.into();
        }
        let found = self.predicate(predicate, &env)?;
        if !found.is_still() {
            self.unstreamable(predicate, Kinds::ANY, "reads the streamed document in a predicate");
            return Ok(false);
        }
        if found.ty.kinds.meets(Kinds::NUMERIC) || self.is_positional(predicate)? {
            self.unstreamable(predicate, Kinds::ANY, "may depend on the position of the node");
            return Ok(false);
        }
        Ok(true)
    }
}
