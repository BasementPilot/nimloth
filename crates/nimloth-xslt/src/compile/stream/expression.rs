//! Classifying expressions (§19.8.8).

use std::rc::Rc;

use nimloth_xdm::node::Axis;
use nimloth_xdm::types::{ItemType, KindTest, SequenceType};
use nimloth_xdm::{QName, Result};
use nimloth_xpath::ast::{BinaryOp, Expr, ExprKind, KeySpecifier, NodeTest};

use super::types::{Kinds, Type, Usage};
use super::{Analysis, Current, Env, General, Posture, Props, Streamed, Sweep, Variable, is_fatal};
use crate::ir::VarRef;
use crate::tree::Elem;

/// How an operand of an expression relates to it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Plain,
    /// With the focus that another operand sets.
    Focused,
    /// The body of an inline function.
    Body,
    /// A predicate.
    Predicate,
}

/// The operands of an expression.
pub(super) fn operands(expr: &Expr) -> Vec<(&Expr, Part)> {
    fn plain(all: Vec<&Expr>) -> Vec<(&Expr, Part)> {
        all.into_iter().map(|e| (e, Part::Plain)).collect()
    }
    match &expr.kind {
        ExprKind::InlineFunction { body, .. } => vec![(body, Part::Body)],
        ExprKind::DynamicCall { function, args } => {
            std::iter::once(&**function).chain(args.iter().flatten()).map(|e| (e, Part::Plain)).collect()
        }
        ExprKind::PartialCall { args, .. } => args.iter().flatten().map(|e| (e, Part::Plain)).collect(),
        ExprKind::MapConstructor(entries) => plain(entries.iter().flat_map(|(k, v)| [k, v]).collect()),
        ExprKind::SquareArray(all) | ExprKind::Sequence(all) | ExprKind::FunctionCall { args: all, .. } => {
            plain(all.iter().collect())
        }
        ExprKind::CurlyArray(e)
        | ExprKind::Unary { operand: e, .. }
        | ExprKind::InstanceOf { expr: e, .. }
        | ExprKind::TreatAs { expr: e, .. }
        | ExprKind::CastAs { expr: e, .. }
        | ExprKind::CastableAs { expr: e, .. } => plain(vec![e]),
        ExprKind::Lookup { base, key } => {
            let mut all: Vec<&Expr> = base.iter().map(|b| &**b).collect();
            if let KeySpecifier::Expr(key) = key {
                all.push(key);
            }
            plain(all)
        }
        ExprKind::Filter { base, predicate } => vec![(base, Part::Plain), (predicate, Part::Predicate)],
        ExprKind::Step { predicates, .. } => predicates.iter().map(|p| (p, Part::Predicate)).collect(),
        ExprKind::Path { lhs, rhs } | ExprKind::SimpleMap { lhs, rhs } => {
            vec![(lhs, Part::Plain), (rhs, Part::Focused)]
        }
        ExprKind::Binary { lhs, rhs, .. } => plain(vec![lhs, rhs]),
        ExprKind::Calculation { first, rest } => {
            plain(std::iter::once(&**first).chain(rest.iter().map(|(_, operand)| operand)).collect())
        }
        ExprKind::If { condition, then_branch, else_branch } => plain(vec![condition, then_branch, else_branch]),
        ExprKind::For { input: a, body: b, .. }
        | ExprKind::Let { value: a, body: b, .. }
        | ExprKind::Quantified { input: a, body: b, .. } => plain(vec![a, b]),
        ExprKind::NamedFunctionRef { .. }
        | ExprKind::Integer(_)
        | ExprKind::Decimal(_)
        | ExprKind::Double(_)
        | ExprKind::String(_)
        | ExprKind::VarRef(_)
        | ExprKind::ContextItem
        | ExprKind::Root
        | ExprKind::Query(_) => Vec::new(),
    }
}

/// An expression without the parentheses around it.
pub(super) fn bare(mut expr: &Expr) -> &Expr {
    while let ExprKind::Sequence(all) = &expr.kind {
        match all.as_slice() {
            [only] => expr = only,
            _ => break,
        }
    }
    expr
}

/// How many levels below the context item all nodes are that a path selects,
/// or below the root if the path starts with `/`.
fn level(expr: &Expr) -> Option<(bool, usize)> {
    match &bare(expr).kind {
        ExprKind::Root => Some((true, 0)),
        ExprKind::ContextItem | ExprKind::Step { axis: Axis::SelfAxis, .. } => Some((false, 0)),
        ExprKind::Step { axis: Axis::Child | Axis::Attribute, .. } => Some((false, 1)),
        ExprKind::Path { lhs, rhs } => match (level(lhs)?, level(rhs)?) {
            ((root, above), (false, below)) => Some((root, above + below)),
            _ => None,
        },
        ExprKind::Filter { base, .. } => level(base),
        ExprKind::Binary { op: BinaryOp::Union, lhs, rhs } => level(lhs).filter(|l| level(rhs) == Some(*l)),
        _ => None,
    }
}

/// Whether `document-node(element(...))` is tested.
fn tests_content(ty: &SequenceType) -> bool {
    matches!(&ty.item, Some(ItemType::Kind(KindTest::Document(Some(_)))))
}

impl Analysis<'_, '_, '_> {
    /// Analyses an expression in an attribute or value template of `elem`.
    pub(super) fn expression(&mut self, elem: &Elem, source: &str, env: &Env) -> Result<Props> {
        self.enter()?;
        let prepared = self.compiler.prepared(&elem.scope)?;
        let ast = match prepared.parse(source, self.compiler.shared.budget) {
            Ok(ast) => ast,
            Err(error) if is_fatal(&error) => return Err(error),
            // It fails when it is evaluated, before it reads anything.
            Err(_) => return Ok(Props::grounded(Kinds::ANY)),
        };
        let mut env = env.clone();
        let Env { posture, ty, .. } = &env;
        env.current = Some(Current { posture: *posture, ty: ty.clone(), repeated: false, pattern: false });
        self.parsed(&ast, source, &env)
    }

    /// Analyses an expression that is parsed already.
    pub(super) fn parsed(&mut self, ast: &Expr, source: &str, env: &Env) -> Result<Props> {
        // Parts are known by their addresses.
        let outer = std::mem::take(&mut self.known);
        let before = std::mem::replace(&mut self.source, source.to_owned());
        let result = self.expr(ast, env);
        self.source = before;
        self.known = outer;
        result
    }

    /// An expression that is not streamable for a reason of its own.
    pub(super) fn unstreamable(&mut self, expr: &Expr, ty: impl Into<Type>, reason: &str) -> Props {
        let text = self.source.get(expr.span.start..expr.span.end).unwrap_or(&self.source);
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        self.blame(|| format!("'{text}' {reason}"));
        Props::roaming(ty)
    }

    /// The result of the general rules for an expression.
    pub(super) fn general(&mut self, expr: &Expr, general: &General, ty: impl Into<Type>) -> Props {
        match general.reason() {
            Some(reason) => self.unstreamable(expr, ty, reason),
            None => general.finish(ty),
        }
    }

    pub(super) fn expr(&mut self, expr: &Expr, env: &Env) -> Result<Props> {
        self.enter()?;
        match &expr.kind {
            ExprKind::Integer(_) | ExprKind::Decimal(_) => Ok(Props::grounded(Kinds::DECIMAL)),
            ExprKind::Double(_) => Ok(Props::grounded(Kinds::DOUBLE)),
            ExprKind::String(_) => Ok(Props::grounded(Kinds::STRING)),
            ExprKind::VarRef(name) => Ok(self.variable(name, env)),
            ExprKind::ContextItem => Ok(Props::new(env.posture, Sweep::Motionless, env.ty.clone())),
            ExprKind::Root => Ok(Self::root(env)),
            ExprKind::Step { axis, test, predicates } => self.step(expr, (*axis, test), predicates, env),
            ExprKind::Path { lhs, rhs } => self.once(expr, env, |this| this.path(expr, lhs, rhs, env)),
            ExprKind::SimpleMap { lhs, rhs } => self.mapping(lhs, rhs, env),
            ExprKind::Filter { base, predicate } => self.filter(expr, base, predicate, env),
            ExprKind::Sequence(all) => self.sequence(expr, all, env),
            ExprKind::Binary { op, lhs, rhs } => self.binary(expr, *op, lhs, rhs, env),
            ExprKind::FunctionCall { name, args, .. } => self.function_call(expr, name, args, env),
            ExprKind::If { condition, then_branch, else_branch } => {
                self.conditional(expr, condition, [then_branch, else_branch], env)
            }
            ExprKind::Calculation { .. } => {
                let mut general = General::default();
                for (operand, _) in operands(expr) {
                    general.push(&self.expr(operand, env)?, Usage::Absorption);
                }
                Ok(self.general(expr, &general, Kinds::ATOMIC))
            }
            _ => self.other_expr(expr, env),
        }
    }

    fn other_expr(&mut self, expr: &Expr, env: &Env) -> Result<Props> {
        use Usage::{Absorption, Inspection, Transmission};
        match &expr.kind {
            ExprKind::For { var, input, body } => {
                let bound = self.expr(input, env)?;
                if bound.posture != Posture::Grounded {
                    let reason = "binds a variable to streamed nodes";
                    return Ok(self.unstreamable(expr, Kinds::ANY, reason));
                }
                self.binding(expr, (var, &bound), (body, Transmission, true), env)
            }
            ExprKind::Let { var, value, body } => {
                let bound = self.expr(value, env)?;
                self.binding(expr, (var, &bound), (body, Transmission, false), env)
            }
            ExprKind::Quantified { var, input, body, .. } => {
                let bound = self.expr(input, env)?;
                if matches!(bound.posture, Posture::Striding | Posture::Crawling) {
                    return self.streamed_test(expr, (var, &bound), body, env);
                }
                let mut result = self.binding(expr, (var, &bound), (body, Inspection, true), env)?;
                result.ty = Kinds::BOOLEAN.into();
                Ok(result)
            }
            ExprKind::InstanceOf { expr: operand, ty } => {
                let usage = if tests_content(ty) { Absorption } else { Inspection };
                self.unary(expr, operand, usage, Kinds::BOOLEAN.into(), env)
            }
            ExprKind::TreatAs { expr: operand, ty } => {
                let operand = self.expr(operand, env)?;
                let target = Type::declared(Some(ty));
                if tests_content(ty) {
                    return Ok(self.unstreamable(expr, target, "looks into a document node"));
                }
                let mut general = General::default();
                general.push(&operand, Transmission);
                Ok(self.general(expr, &general, target))
            }
            ExprKind::CastAs { expr: operand, target, .. } => {
                self.unary(expr, operand, Absorption, Kinds::of_cast(target).into(), env)
            }
            ExprKind::CastableAs { expr: operand, .. } => {
                self.unary(expr, operand, Absorption, Kinds::BOOLEAN.into(), env)
            }
            ExprKind::Unary { operand, .. } => self.unary(expr, operand, Absorption, Kinds::NUMERIC.into(), env),
            ExprKind::MapConstructor(entries) => self.map_constructor(expr, entries, env),
            ExprKind::SquareArray(members) => self.array(expr, members, env),
            ExprKind::CurlyArray(members) => self.array(expr, std::slice::from_ref(members), env),
            ExprKind::Lookup { base, key } => self.lookup(expr, base.as_deref(), key, env),
            ExprKind::DynamicCall { function, args } => self.dynamic_call(expr, function, args, env),
            ExprKind::PartialCall { name, args, .. } => self.partial_call(expr, name, args, env),
            ExprKind::NamedFunctionRef { name, arity } => Ok(self.function_reference(expr, name, *arity, env)),
            ExprKind::InlineFunction { .. } => self.inline_function(expr, env),
            _ => Ok(self.unstreamable(expr, Kinds::ANY, "is not known")),
        }
    }

    /// References to variables (§19.8.8.12). If those to streamed nodes are
    /// evaluated repeatedly, the nodes can be read already, so that only
    /// their start and their ancestors are available as with `fn:current`.
    /// The specification says in notes that such references are not
    /// "singular", but not what follows from it.
    fn variable(&self, name: &QName, env: &Env) -> Props {
        if let Some(variable) = self.locals.iter().rev().find(|v| v.name == *name) {
            let ty = variable.ty.clone();
            return match &variable.streamed {
                None => Props::grounded(ty),
                Some(s) if s.depth == env.depth => Props::new(s.posture, s.sweep, ty),
                Some(s) if s.sweep == Sweep::Motionless => Props::new(Posture::Climbing, s.sweep, ty),
                Some(_) => Props::roaming(ty),
            };
        }
        let Some(VarRef::Global(symbol)) = self.compiler.variable(None, &super::super::Unit::default(), name) else {
            return Props::grounded(Kinds::ANY);
        };
        let program = &self.compiler.shared.program;
        let global = program.global_symbols.get(symbol).and_then(|i| program.globals.get(*i));
        let mut ty = Type::declared(global.and_then(|g| g.value.ty.as_ref()));
        if ty.item.is_none() {
            ty.item = self.globals.get(&symbol).cloned();
        }
        Props::grounded(ty)
    }

    /// `/`, which stands for the context item if that is a document, and
    /// else for its outermost ancestor (§19.8.9.18).
    pub(super) fn root(env: &Env) -> Props {
        let posture = match env.posture {
            Posture::Striding if env.ty.kinds == Kinds::DOCUMENT => Posture::Striding,
            Posture::Striding | Posture::Crawling => Posture::Climbing,
            other => other,
        };
        Props::new(posture, Sweep::Motionless, Kinds::DOCUMENT)
    }

    fn step(&mut self, expr: &Expr, step: (Axis, &NodeTest), predicates: &[Expr], env: &Env) -> Result<Props> {
        let (axis, test) = step;
        let kinds = env.ty.kinds.step(axis, test);
        let (posture, sweep) = transition(env.posture, axis, kinds);
        let selected = Props::new(posture, sweep, kinds);
        if selected.is_roaming() {
            let reason = match env.posture {
                Posture::Roaming => "needs a context item that can be streamed",
                Posture::Climbing => "goes down from an ancestor",
                Posture::Crawling => "goes on from nodes that can be in each other",
                _ => "goes to nodes that are not available",
            };
            self.unstreamable(expr, kinds, reason);
        }
        let inner = env.focus_on(&selected);
        let mut single = false;
        let mut moving = None;
        for predicate in predicates {
            let found = self.predicate(predicate, &inner)?;
            let descends = matches!(axis, Axis::Descendant | Axis::DescendantOrSelf);
            single |= env.posture == Posture::Striding
                && descends
                && found.ty.kinds.is_within(Kinds::NUMERIC)
                && !self.uses_focus(predicate)?;
            if !found.is_still() {
                moving = moving.or(Some(predicate));
            }
        }
        if env.posture == Posture::Grounded || kinds.is_empty() || selected.is_roaming() {
            return Ok(selected);
        }
        if single {
            return Ok(Props::new(Posture::Striding, Sweep::Consuming, kinds));
        }
        match moving {
            Some(predicate) => Ok(self.unstreamable(predicate, kinds, "reads the streamed document in a predicate")),
            None => Ok(selected),
        }
    }

    /// Analyses a path or predicate only once in an environment. Rules look
    /// at them several times, which must not add up if they are in each
    /// other.
    fn once(&mut self, expr: &Expr, env: &Env, analyse: impl FnOnce(&mut Self) -> Result<Props>) -> Result<Props> {
        let key = (std::ptr::from_ref(expr) as usize, env.key());
        if let Some((found, reason)) = self.known.get(&key).cloned() {
            if self.reason.is_none() {
                self.reason = reason;
            }
            return Ok(found);
        }
        let before = self.reason.take();
        let result = analyse(self)?;
        self.known.insert(key, (result.clone(), self.reason.clone()));
        if before.is_some() {
            self.reason = before;
        }
        Ok(result)
    }

    /// A predicate with the focus that `env` has already.
    pub(super) fn predicate(&mut self, expr: &Expr, env: &Env) -> Result<Props> {
        self.once(expr, env, |this| {
            let mut result = this.expr(expr, env)?;
            if matches!(bare(expr).kind, ExprKind::Binary { op: BinaryOp::Arithmetic(_), .. }) {
                // Other results have no effective boolean value (§19.1).
                result.ty = Kinds::NUMERIC.into();
            }
            Ok(result)
        })
    }

    /// Whether an expression depends on its own focus (§19.8.8.9).
    fn uses_focus(&mut self, expr: &Expr) -> Result<bool> {
        self.enter()?;
        match &expr.kind {
            ExprKind::ContextItem | ExprKind::Step { .. } | ExprKind::Root => return Ok(true),
            ExprKind::Lookup { base: None, .. } => return Ok(true),
            ExprKind::FunctionCall { name, args, .. } if self.reads_focus(name, args.len()) => return Ok(true),
            ExprKind::PartialCall { name, args, .. } if self.reads_focus(name, args.len()) => return Ok(true),
            ExprKind::NamedFunctionRef { name, arity } => return Ok(self.reads_focus(name, *arity)),
            _ => {}
        }
        for (operand, part) in operands(expr) {
            if part == Part::Plain && self.uses_focus(operand)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Path expressions (§19.8.8.8).
    fn path(&mut self, expr: &Expr, lhs: &Expr, rhs: &Expr, env: &Env) -> Result<Props> {
        // What is said about a path may turn out to be wrong.
        let reason = self.reason.clone();
        if let Some(result) = self.descent(lhs, rhs, env)? {
            return Ok(result);
        }
        self.reason.clone_from(&reason);
        let result = self.mapping(lhs, rhs, env)?;
        if !result.is_roaming() || env.posture != Posture::Striding || !self.is_scanning(expr, env)? {
            return Ok(result);
        }
        self.reason = reason;
        let posture = if result.ty.kinds.meets(Kinds::ELEMENT) { Posture::Crawling } else { Posture::Striding };
        Ok(Props::new(posture, Sweep::Consuming, result.ty))
    }

    /// `a//b` as `a/descendant::b`, which is the same if no predicate of `b`
    /// depends on the position. By the letter of §19.8.8.8 only those paths
    /// with `//` can be streamed that are scanning; §19.10 leaves it to
    /// processors to find out that others can be, too.
    fn descent(&mut self, lhs: &Expr, rhs: &Expr, env: &Env) -> Result<Option<Props>> {
        let ExprKind::Step { axis: Axis::Child, test, predicates } = &rhs.kind else { return Ok(None) };
        let ExprKind::Path { lhs: base, rhs: middle } = &lhs.kind else { return Ok(None) };
        let ExprKind::Step { axis: Axis::DescendantOrSelf, test: every, predicates: none } = &middle.kind else {
            return Ok(None);
        };
        if !none.is_empty() || !matches!(**every, NodeTest::Kind(KindTest::AnyNode)) {
            return Ok(None);
        }
        let items = self.expr(base, env)?;
        if items.posture != Posture::Striding {
            return Ok(None);
        }
        let inner = env.focus_on(&items);
        let step = (Axis::Descendant, &**test);
        let kinds = items.ty.kinds.step(step.0, step.1);
        let (posture, sweep) = transition(items.posture, step.0, kinds);
        let selected = inner.focus_on(&Props::new(posture, sweep, kinds));
        for predicate in predicates {
            let found = self.predicate(predicate, &selected)?;
            if found.ty.kinds.meets(Kinds::NUMERIC) || self.is_positional(predicate)? {
                return Ok(None);
            }
        }
        let result = self.step(rhs, step, predicates, &inner)?;
        Ok(Some(Props::new(result.posture, result.sweep.max(items.sweep), result.ty)))
    }

    /// `a!b`, and paths before they are found to be scanning.
    fn mapping(&mut self, lhs: &Expr, rhs: &Expr, env: &Env) -> Result<Props> {
        let items = self.expr(lhs, env)?;
        let result = self.expr(rhs, &env.focus_on(&items))?;
        Ok(Props::new(result.posture, result.sweep.max(items.sweep), result.ty))
    }

    /// Filter expressions (§19.8.8.10).
    fn filter(&mut self, expr: &Expr, base: &Expr, predicate: &Expr, env: &Env) -> Result<Props> {
        let items = self.expr(base, env)?;
        let found = self.predicate(predicate, &env.focus_on(&items))?;
        if items.posture == Posture::Crawling
            && found.ty.kinds.is_within(Kinds::NUMERIC)
            && !self.uses_focus(predicate)?
        {
            return Ok(Props::new(Posture::Striding, items.sweep, items.ty));
        }
        if !found.is_still() {
            return Ok(self.unstreamable(expr, items.ty, "reads the streamed document in a predicate"));
        }
        Ok(items)
    }

    fn sequence(&mut self, expr: &Expr, all: &[Expr], env: &Env) -> Result<Props> {
        if let [only] = all {
            return self.expr(only, env);
        }
        let mut general = General::default();
        let mut kinds = Kinds::NONE;
        for item in all {
            let item = self.expr(item, env)?;
            kinds = kinds | item.ty.kinds;
            general.push(&item, Usage::Transmission);
        }
        Ok(self.general(expr, &general, kinds))
    }

    fn unary(&mut self, expr: &Expr, operand: &Expr, usage: Usage, ty: Type, env: &Env) -> Result<Props> {
        let operand = self.expr(operand, env)?;
        let mut general = General::default();
        general.push(&operand, usage);
        Ok(self.general(expr, &general, ty))
    }

    fn binary(&mut self, expr: &Expr, op: BinaryOp, lhs: &Expr, rhs: &Expr, env: &Env) -> Result<Props> {
        let (a, b) = (self.expr(lhs, env)?, self.expr(rhs, env)?);
        let (usage, kinds) = match op {
            BinaryOp::Union | BinaryOp::Intersect | BinaryOp::Except => {
                let mut result = self.combination(expr, op, &a, &b);
                if result.posture == Posture::Crawling {
                    // A part of nodes that are not in each other.
                    let part = match op {
                        BinaryOp::Union => false,
                        BinaryOp::Intersect => a.posture == Posture::Striding || b.posture == Posture::Striding,
                        _ => a.posture == Posture::Striding,
                    };
                    if part {
                        result.posture = Posture::Striding;
                    }
                    result.separate = level(lhs).is_some_and(|l| level(rhs) == Some(l));
                }
                return Ok(result);
            }
            BinaryOp::Or | BinaryOp::And | BinaryOp::Is | BinaryOp::Precedes | BinaryOp::Follows => {
                (Usage::Inspection, Kinds::BOOLEAN)
            }
            BinaryOp::General(_) | BinaryOp::Value(_) => (Usage::Absorption, Kinds::BOOLEAN),
            BinaryOp::Concat => (Usage::Absorption, Kinds::STRING),
            BinaryOp::Range => (Usage::Absorption, Kinds::DECIMAL),
            BinaryOp::Arithmetic(_) => (Usage::Absorption, Kinds::ATOMIC),
        };
        let mut general = General::default();
        general.push(&a, usage);
        general.push(&b, usage);
        Ok(self.general(expr, &general, kinds))
    }

    /// `union`, `intersect` and `except` (§19.8.8.4).
    fn combination(&mut self, expr: &Expr, op: BinaryOp, a: &Props, b: &Props) -> Props {
        let kinds = match op {
            BinaryOp::Union => a.ty.kinds | b.ty.kinds,
            BinaryOp::Intersect => a.ty.kinds & b.ty.kinds,
            _ => a.ty.kinds,
        };
        let down = |p: &Props| matches!(p.posture, Posture::Striding | Posture::Crawling);
        let sweep = a.sweep.max(b.sweep);
        if a.is_roaming() || b.is_roaming() {
            Props::roaming(kinds)
        } else if a.is_fixed() {
            Props::new(b.posture, b.sweep, kinds)
        } else if b.is_fixed() {
            Props::new(a.posture, a.sweep, kinds)
        } else if a.posture == Posture::Climbing && b.posture == Posture::Climbing {
            Props::new(Posture::Climbing, sweep, kinds)
        } else if down(a) && down(b) {
            Props::new(Posture::Crawling, sweep, kinds)
        } else {
            self.unstreamable(expr, kinds, "combines streamed nodes of different kinds")
        }
    }

    fn conditional(&mut self, expr: &Expr, condition: &Expr, branches: [&Expr; 2], env: &Env) -> Result<Props> {
        let mut general = General::default();
        let condition = self.expr(condition, env)?;
        general.push(&condition, Usage::Inspection);
        let mut kinds = Kinds::NONE;
        for branch in branches {
            let branch = self.expr(branch, env)?;
            kinds = kinds | branch.ty.kinds;
            general.push_choice(&branch, Usage::Transmission);
        }
        Ok(self.general(expr, &general, kinds))
    }

    /// An expression that binds a variable to the result of another one.
    fn binding(
        &mut self,
        expr: &Expr,
        (name, bound): (&QName, &Props),
        (body, usage, repeated): (&Expr, Usage, bool),
        env: &Env,
    ) -> Result<Props> {
        self.locals.push(Variable { name: name.clone(), ty: bound.ty.clone(), streamed: None });
        let result = if repeated { self.expr(body, &env.repeated()) } else { self.expr(body, env) };
        self.locals.pop();
        let result = result?;
        let mut general = General::default();
        general.push(bound, Usage::Navigation);
        general.operand(&result, usage, repeated, false);
        Ok(self.general(expr, &general, result.ty))
    }

    /// Quantified expressions about streamed nodes. §19.8.8.3 forbids them
    /// since variables cannot be bound to such nodes, but they are as good as
    /// predicates: `some $x in a satisfies $x/@b` is `a ! @b`.
    fn streamed_test(&mut self, expr: &Expr, (name, items): (&QName, &Props), body: &Expr, env: &Env) -> Result<Props> {
        let inner = env.repeated();
        let streamed = Streamed { posture: items.posture, sweep: Sweep::Motionless, depth: inner.depth };
        self.locals.push(Variable { name: name.clone(), ty: items.ty.clone(), streamed: Some(streamed) });
        let found = self.expr(body, &inner);
        self.locals.pop();
        let mut general = General::default();
        general.push(&found?, Usage::Inspection);
        let found = self.general(expr, &general, Kinds::BOOLEAN);
        if items.posture == Posture::Crawling && !found.is_still() {
            return Ok(self.unstreamable(expr, Kinds::BOOLEAN, "reads nodes that can be in each other"));
        }
        Ok(Props::new(found.posture, found.sweep.max(items.sweep), Kinds::BOOLEAN))
    }

    /// Map constructors follow the rules of `xsl:map` (§19.8.8.17): the
    /// entries can all read the streamed document.
    fn map_constructor(&mut self, expr: &Expr, entries: &[(Expr, Expr)], env: &Env) -> Result<Props> {
        let ty = Type::of_item(&ItemType::AnyMap);
        let mut sweep = Sweep::Motionless;
        for (key, value) in entries {
            let mut general = General::default();
            let (key, value) = (self.expr(key, env)?, self.expr(value, env)?);
            general.push(&key, Usage::Absorption);
            general.push(&value, Usage::Navigation);
            sweep = sweep.max(self.general(expr, &general, Kinds::FUNCTION).sweep);
        }
        Ok(Props::new(Posture::Grounded, sweep, ty))
    }

    fn array(&mut self, expr: &Expr, members: &[Expr], env: &Env) -> Result<Props> {
        let mut general = General::default();
        for member in members {
            let member = self.expr(member, env)?;
            general.push(&member, Usage::Navigation);
        }
        Ok(self.general(expr, &general, Type::of_item(&ItemType::AnyArray)))
    }

    fn lookup(&mut self, expr: &Expr, base: Option<&Expr>, key: &KeySpecifier, env: &Env) -> Result<Props> {
        let base = match base {
            Some(base) => self.expr(base, env)?,
            None => Props::new(env.posture, Sweep::Motionless, env.ty.clone()),
        };
        let mut general = General::default();
        general.push(&base, Usage::Inspection);
        if let KeySpecifier::Expr(key) = key {
            let key = self.expr(key, env)?;
            general.push(&key, Usage::Absorption);
        }
        Ok(self.general(expr, &general, base.ty.value()))
    }

    /// Inline functions (§19.8.8.16).
    fn inline_function(&mut self, expr: &Expr, env: &Env) -> Result<Props> {
        let ExprKind::InlineFunction { params, result, body } = &expr.kind else {
            return Ok(Props::grounded(Kinds::FUNCTION));
        };
        let any = SequenceType::any();
        let signature = nimloth_xdm::types::FunctionTest {
            params: params.iter().map(|p| p.ty.clone().unwrap_or_else(|| any.clone())).collect(),
            result: result.as_deref().cloned().unwrap_or(any),
        };
        let ty = Type::of_item(&ItemType::TypedFunction(Box::new(signature)));
        let reason = self.reason.clone();
        let locals = self.locals.len();
        for param in params {
            let ty = Type::declared(param.ty.as_ref());
            self.locals.push(Variable { name: param.name.clone(), ty, streamed: None });
        }
        let keeps = self.mentions_streamed(body);
        let body = self.expr(body, &env.unfocused());
        self.locals.truncate(locals);
        body?;
        self.reason = reason;
        if keeps? {
            return Ok(self.unstreamable(expr, ty, "keeps the parameter with streamed nodes"));
        }
        Ok(Props::grounded(ty))
    }

    /// Whether an expression refers to a streaming parameter.
    pub(super) fn mentions_streamed(&mut self, expr: &Expr) -> Result<bool> {
        self.enter()?;
        if let ExprKind::VarRef(name) = &expr.kind {
            return Ok(self.locals.iter().rev().find(|v| v.name == *name).is_some_and(|v| v.streamed.is_some()));
        }
        let locals = self.locals.len();
        let mut found = false;
        for (operand, _) in operands(expr) {
            found = found || self.mentions_streamed(operand)?;
            // The operand after the value of a variable is its scope.
            if let ExprKind::For { var, .. } | ExprKind::Let { var, .. } | ExprKind::Quantified { var, .. } = &expr.kind
            {
                self.locals.push(Variable { name: (**var).clone(), ty: Kinds::ANY.into(), streamed: None });
            }
        }
        self.locals.truncate(locals);
        Ok(found)
    }

    /// What is known about the function, map or array that an expression
    /// constructs, for variables without a declared type.
    pub(super) fn constructed(&self, expr: &Expr) -> Option<Rc<ItemType>> {
        match &bare(expr).kind {
            ExprKind::MapConstructor(_) => Some(Rc::new(ItemType::AnyMap)),
            ExprKind::SquareArray(_) | ExprKind::CurlyArray(_) => Some(Rc::new(ItemType::AnyArray)),
            ExprKind::InlineFunction { params, result, .. } => {
                let any = SequenceType::any;
                let params = params.iter().map(|p| p.ty.clone().unwrap_or_else(any)).collect();
                let result = result.as_deref().cloned().unwrap_or_else(any);
                let signature = nimloth_xdm::types::FunctionTest { params, result };
                Some(Rc::new(ItemType::TypedFunction(Box::new(signature))))
            }
            ExprKind::NamedFunctionRef { name, arity } => self.signature_of(name, *arity).map(Rc::new),
            ExprKind::FunctionCall { name, args, .. } => {
                let definition = self.compiler.package.library.lookup(name, args.len())?;
                Type::declared(Some(&definition.signature().return_type)).item
            }
            _ => None,
        }
    }
}

/// The posture and sweep of steps without predicates (§19.8.8.9).
fn transition(context: Posture, axis: Axis, kinds: Kinds) -> (Posture, Sweep) {
    use Posture::{Climbing, Crawling, Grounded, Roaming, Striding};
    use Sweep::{Consuming, FreeRanging, Motionless};
    if context == Roaming {
        return (Roaming, FreeRanging);
    }
    if context == Grounded || kinds.is_empty() {
        return (Grounded, Motionless);
    }
    let elements = kinds.meets(Kinds::ELEMENT);
    match (context, axis) {
        (_, Axis::Parent | Axis::Ancestor | Axis::AncestorOrSelf) | (Climbing, Axis::SelfAxis) => {
            (Climbing, Motionless)
        }
        (_, Axis::Attribute | Axis::Namespace) | (Striding, Axis::SelfAxis) => (Striding, Motionless),
        (Striding, Axis::Child) => (Striding, Consuming),
        (Striding, Axis::Descendant | Axis::DescendantOrSelf) if elements => (Crawling, Consuming),
        (Striding, Axis::Descendant | Axis::DescendantOrSelf) => (Striding, Consuming),
        (Crawling, Axis::SelfAxis) if elements => (Crawling, Motionless),
        (Crawling, Axis::SelfAxis) => (Striding, Motionless),
        _ => (Roaming, FreeRanging),
    }
}
