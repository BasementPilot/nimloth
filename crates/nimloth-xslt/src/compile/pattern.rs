//! Compiling patterns (§5.5). The grammar of patterns is a part of that of
//! expressions, so that the XPath parser reads them.

use std::sync::Arc;

use nimloth_xdm::node::Axis;
use nimloth_xdm::types::KindTest;
use nimloth_xdm::{Error, Result, namespaces};
use nimloth_xpath::PreparedContext;
use nimloth_xpath::ast::{BinaryOp, Expr, ExprKind, NodeTest};
use nimloth_xsd::Schema;

use super::{Compiler, Unit, locate_in};
use crate::ir::{Pattern, Predicate, Step, VarRef, Xp};
use crate::profile::ProfileKind;
use crate::tree::Elem;

/// Functions that have no value in patterns, with the error for them.
const ABSENT: [(&str, &str); 4] = [
    ("current-group", "XTSE1060"),
    ("current-grouping-key", "XTSE1070"),
    ("current-merge-group", "XTSE3470"),
    ("current-merge-key", "XTSE3500"),
];

/// The rest of an expression after white space and comments.
fn after_space(text: &str) -> &str {
    let mut rest = text.trim_start();
    while let Some(mut inner) = rest.strip_prefix("(:") {
        let mut depth = 1_usize;
        while depth > 0 {
            let Some((at, is_start)) = [("(:", true), (":)", false)]
                .iter()
                .filter_map(|(mark, is_start)| inner.find(mark).map(|at| (at, *is_start)))
                .min()
            else {
                return "";
            };
            depth = if is_start { depth + 1 } else { depth - 1 };
            inner = inner.get(at + 2..).unwrap_or_default();
        }
        rest = inner.trim_start();
    }
    rest
}

/// What the parts of one pattern have in common.
struct Source<'a> {
    elem: &'a Elem,
    unit: &'a Unit,
    text: Arc<str>,
    /// Whether nothing in the text can depend on the current item.
    is_fixed: bool,
    prepared: &'a PreparedContext,
}

impl Compiler<'_, '_> {
    /// Compiles a pattern.
    /// A pattern whose place is known when it fails.
    pub(super) fn located_pattern(&mut self, elem: &Elem, unit: &Unit, source: &str) -> Result<Arc<Pattern>> {
        let pattern = Arc::new(self.pattern(elem, unit, source)?);
        let key = (ProfileKind::Pattern, Arc::as_ptr(&pattern) as usize);
        self.shared.program.places.add(key, source, elem.module().as_deref(), elem.node.line());
        Ok(pattern)
    }

    pub(super) fn pattern(&mut self, elem: &Elem, unit: &Unit, source: &str) -> Result<Pattern> {
        let prepared = self.prepared(&elem.scope)?;
        let invalid = |e: Error| match e.code().local_name() {
            "XPST0003" => {
                let message = format!("{}: '{source}' is not a pattern: {}", elem.describe(), e.message());
                let error = Error::new("XTSE0340", message);
                locate_in(e.span().map(|span| error.clone().with_span(span)).unwrap_or(error), elem, Some(source))
            }
            _ => locate_in(e, elem, Some(source)),
        };
        let ast = prepared.parse(source, self.shared.budget).map_err(invalid)?;
        // The whole pattern is searched, which can only find too much.
        let is_fixed = !["current", "function-lookup"].iter().any(|name| source.contains(name));
        let source = Source { elem, unit, text: Arc::from(source), is_fixed, prepared: &prepared };
        if let Some(predicates) = item_predicates(&ast) {
            if after_space(&source.text).starts_with('(') {
                return Err(Self::wrong(&source));
            }
            return Ok(Pattern::Item(self.predicates(&source, &predicates)?));
        }
        self.union(&source, &ast)
    }

    fn wrong(source: &Source<'_>) -> Error {
        source.elem.error("XTSE0340", format!("'{}' is not a pattern", source.text))
    }

    /// `UnionExprP` and `IntersectExceptExprP`
    fn union(&mut self, source: &Source<'_>, expr: &Expr) -> Result<Pattern> {
        if self.shared.guard.exhausted() {
            return Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, "the pattern is nested too deeply"));
        }
        let ExprKind::Binary { op, lhs, rhs } = &expr.kind else { return self.path(source, expr, true) };
        let (a, b) = (self.union(source, lhs)?, self.union(source, rhs)?);
        Ok(match op {
            BinaryOp::Union => {
                let mut all = match a {
                    Pattern::Union(all) => all,
                    other => vec![other],
                };
                match b {
                    Pattern::Union(more) => all.extend(more),
                    other => all.push(other),
                }
                Pattern::Union(all)
            }
            BinaryOp::Intersect => Pattern::Intersect(Box::new(a), Box::new(b)),
            BinaryOp::Except => Pattern::Except(Box::new(a), Box::new(b)),
            _ => return Err(Self::wrong(source)),
        })
    }

    /// `PathExprP`; rooted paths can only be at the start, also at that of an expression in parentheses.
    fn path(&mut self, source: &Source<'_>, expr: &Expr, first: bool) -> Result<Pattern> {
        if self.shared.guard.exhausted() {
            return Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, "the pattern is nested too deeply"));
        }
        // They have no node of their own, but belong to the range of what is in them.
        let in_parentheses = |e: &Expr| source.text.get(e.span.start..).is_some_and(|text| text.starts_with('('));
        match &expr.kind {
            ExprKind::Root if first => Ok(Pattern::Root),
            ExprKind::Path { lhs, rhs } => {
                let (a, b) = (self.path(source, lhs, first)?, self.path(source, rhs, in_parentheses(rhs))?);
                Ok(Pattern::Path(Box::new(a), Box::new(b)))
            }
            ExprKind::Step { axis, test, predicates } => {
                let allowed = matches!(
                    axis,
                    Axis::Child
                        | Axis::Descendant
                        | Axis::DescendantOrSelf
                        | Axis::SelfAxis
                        | Axis::Attribute
                        | Axis::Namespace
                );
                if !allowed {
                    return Err(Self::wrong(source));
                }
                // §5.5.3: without an axis, the test is for the node itself.
                let is_document = matches!(test.as_ref(), NodeTest::Kind(KindTest::Document(_)));
                let text = source.text.get(expr.span.start..).unwrap_or_default();
                let mut text = after_space(text);
                while let Some(inner) = text.strip_prefix('(') {
                    text = after_space(inner);
                }
                let given = !text.starts_with("document-node");
                let axis = if first && is_document && !given { &Axis::SelfAxis } else { axis };
                let predicates: Vec<&Expr> = predicates.iter().collect();
                let predicates = self.predicates(source, &predicates)?;
                Ok(Pattern::Step(Step { axis: *axis, test: (**test).clone(), predicates }))
            }
            ExprKind::Filter { base, predicate } => {
                let base = self.path(source, base, first)?;
                let mut more = self.predicates(source, &[predicate])?;
                Ok(match base {
                    Pattern::Filter(base, mut predicates) => {
                        predicates.append(&mut more);
                        Pattern::Filter(base, predicates)
                    }
                    other => Pattern::Filter(Box::new(other), more),
                })
            }
            ExprKind::Binary { .. } => self.union(source, expr),
            ExprKind::VarRef(_) if first => Ok(Pattern::Nodes(self.part(source, expr)?)),
            ExprKind::FunctionCall { name, args, .. } if first => {
                let known = name.namespace() == Some(namespaces::FN)
                    && matches!(name.local_name(), "doc" | "id" | "element-with-id" | "key" | "root");
                let literal = |e: &Expr| {
                    matches!(
                        e.kind,
                        ExprKind::String(_)
                            | ExprKind::Integer(_)
                            | ExprKind::Decimal(_)
                            | ExprKind::Double(_)
                            | ExprKind::VarRef(_)
                    )
                };
                let root = name.local_name() == "root" && args.is_empty();
                if !known || !(root || args.iter().all(literal)) || (args.is_empty() && !root) {
                    return Err(Self::wrong(source));
                }
                Ok(Pattern::Nodes(self.part(source, expr)?))
            }
            // Parentheses around a single item have no node of their own.
            ExprKind::Sequence(items) if items.len() == 1 => match items.first() {
                Some(item) => self.union(source, item),
                None => Err(Self::wrong(source)),
            },
            _ => Err(Self::wrong(source)),
        }
    }

    fn predicates(&mut self, source: &Source<'_>, predicates: &[&Expr]) -> Result<Vec<Predicate>> {
        predicates
            .iter()
            .map(|p| {
                let expression = self.part(source, p)?;
                let positional = match &expression {
                    Xp::Expression(e, ..) => !e.ignores_position(),
                    Xp::Failure(_) => false,
                };
                let shared = match &expression {
                    Xp::Expression(_, variables, _) => {
                        source.is_fixed && !variables.iter().any(|v| matches!(v, VarRef::Local(_)))
                    }
                    Xp::Failure(_) => false,
                };
                Ok(Predicate { expression, positional, shared })
            })
            .collect()
    }

    /// Compiles an expression in a pattern.
    fn part(&mut self, source: &Source<'_>, expr: &Expr) -> Result<Xp> {
        let Source { elem, unit, text, prepared, .. } = source;
        let compiled = prepared.compile_part(expr, text, self.shared.budget, &|name| {
            self.variable(Some(&elem.scope), unit, name).is_some()
        });
        if let Ok(compiled) = &compiled {
            for (name, code) in ABSENT {
                if compiled.calls(Some(namespaces::FN), name) {
                    return Err(elem.error(code, format!("fn:{name} is not permitted in a pattern")));
                }
            }
        }
        self.placed(elem, unit, text, compiled)
    }
}

/// The predicates of `.[...]`.
fn item_predicates(expr: &Expr) -> Option<Vec<&Expr>> {
    match &expr.kind {
        ExprKind::ContextItem => Some(Vec::new()),
        ExprKind::Filter { base, predicate } => {
            let mut predicates = item_predicates(base)?;
            predicates.push(predicate);
            Some(predicates)
        }
        _ => None,
    }
}

/// The alternatives of a pattern that are rules of their own (§6.5), with
/// their default priorities.
pub(super) fn alternatives(pattern: Pattern) -> Vec<(Pattern, f64)> {
    match pattern {
        Pattern::Union(all) => all.into_iter().flat_map(alternatives).collect(),
        other => {
            let priority = priority(&other);
            vec![(other, priority)]
        }
    }
}

/// The default priority of a pattern (§6.5).
fn priority(pattern: &Pattern) -> f64 {
    match pattern {
        Pattern::Root => -0.5,
        Pattern::Item(predicates) if predicates.is_empty() => -1.0,
        Pattern::Item(_) => 1.0,
        Pattern::Intersect(a, _) | Pattern::Except(a, _) => priority(a),
        // Any axis can come before the test. Paths such as `//a` have more than one step.
        Pattern::Step(step) if step.predicates.is_empty() => test_priority(&step.test),
        _ => 0.5,
    }
}

fn test_priority(test: &NodeTest) -> f64 {
    match test {
        NodeTest::Name(_) => 0.0,
        NodeTest::AnyName => -0.5,
        NodeTest::Namespace(_) | NodeTest::LocalName(_) => -0.25,
        NodeTest::Kind(kind) => kind_priority(kind),
    }
}

fn kind_priority(kind: &KindTest) -> f64 {
    match kind {
        KindTest::Element(t) | KindTest::Attribute(t) => match (&t.name, &t.type_name) {
            (None, None) => -0.5,
            (None, Some(_)) | (Some(_), None) => 0.0,
            (Some(_), Some(_)) => 0.25,
        },
        KindTest::SchemaElement(_) | KindTest::SchemaAttribute(_) => 0.25,
        KindTest::ProcessingInstruction(Some(_)) => 0.0,
        KindTest::Document(Some(inner)) => kind_priority(inner),
        _ => -0.5,
    }
}

/// In modes with `typed="strict"` or `"lax"`, the name of an element in the
/// first step of a path stands for `schema-element(name)` (§6.6.3).
pub(super) fn typed(pattern: &Pattern, schema: Option<&Schema>, strict: bool) -> Result<Pattern> {
    let same = |p: &Pattern| typed(p, schema, strict).map(Box::new);
    Ok(match pattern {
        Pattern::Step(step) => {
            let NodeTest::Name(name) = &step.test else { return Ok(pattern.clone()) };
            if matches!(step.axis, Axis::Attribute | Axis::Namespace) {
                return Ok(pattern.clone());
            }
            match schema.and_then(|s| s.components().element_declaration(name)) {
                Some(declared) => {
                    let test = NodeTest::Kind(KindTest::SchemaElement(declared));
                    Pattern::Step(Step { test, ..step.clone() })
                }
                None if strict => {
                    let message = format!("the schema does not declare the element '{}' of a pattern", name.lexical());
                    return Err(Error::new("XTSE3105", message));
                }
                None => pattern.clone(),
            }
        }
        Pattern::Union(all) => Pattern::Union(all.iter().map(|p| typed(p, schema, strict)).collect::<Result<_>>()?),
        Pattern::Intersect(a, b) => Pattern::Intersect(same(a)?, same(b)?),
        Pattern::Except(a, b) => Pattern::Except(same(a)?, same(b)?),
        Pattern::Filter(base, predicates) => Pattern::Filter(same(base)?, predicates.clone()),
        Pattern::Path(a, b) if is_start(a) => Pattern::Path(a.clone(), same(b)?),
        Pattern::Path(a, b) => Pattern::Path(same(a)?, b.clone()),
        Pattern::Root | Pattern::Nodes(_) | Pattern::Item(_) => pattern.clone(),
    })
}

/// Whether a relative path can follow: `/`, `//`, `id('x')/` and so on.
fn is_start(pattern: &Pattern) -> bool {
    match pattern {
        Pattern::Root | Pattern::Nodes(_) => true,
        Pattern::Path(a, b) => {
            let any = matches!(&**b, Pattern::Step(Step { axis: Axis::DescendantOrSelf, test, predicates })
                if predicates.is_empty() && *test == NodeTest::Kind(KindTest::AnyNode));
            any && matches!(&**a, Pattern::Root | Pattern::Nodes(_))
        }
        _ => false,
    }
}

/// Shares a pattern among the rules of several modes.
pub(super) fn share(pattern: Pattern) -> Arc<Pattern> {
    Arc::new(pattern)
}
