//! The tree-walking evaluator over the compiled IR.
//!
//! Evaluation is explicit about its context: the focus is passed down as a
//! parameter, local variables live in a slot vector owned by the
//! [`Evaluator`], and there is no global mutable state.

mod call;
mod compare;
mod path;

use std::collections::HashMap;

use pegnix_functions::EvaluationLimits;
use pegnix_xdm::atomic::{arithmetic, cast, cast_string_to_qname, negate};
use pegnix_xdm::{AtomicType, AtomicValue, Error, Item, Result, Sequence};

use crate::compile::ir::{Ir, IrKind};
use crate::static_context::StaticContext;

/// The focus: context item, position and size (XPath 3.1 §2.1.2).
pub(crate) struct Focus {
    pub item: Item,
    pub position: usize,
    pub size: usize,
}

/// Everything the evaluator needs besides the IR.
pub(crate) struct Environment<'a> {
    pub externals: &'a [Sequence],
    pub limits: &'a EvaluationLimits,
    pub namespaces: &'a HashMap<String, String>,
    pub default_element_namespace: Option<&'a str>,
    pub base_uri: Option<&'a str>,
}

pub(crate) struct Evaluator<'a> {
    env: &'a Environment<'a>,
    locals: Vec<Sequence>,
    depth: usize,
}

/// Evaluates a closed constant expression at compile time.
pub(crate) fn evaluate_constant(ir: &Ir, context: &StaticContext) -> Result<Sequence> {
    let limits = EvaluationLimits::default();
    let env = Environment {
        externals: &[],
        limits: &limits,
        namespaces: context.namespaces(),
        default_element_namespace: context.default_element_namespace(),
        base_uri: context.base_uri(),
    };
    Evaluator::new(&env, 0).eval(ir, None)
}

fn single_atomic(seq: Sequence, what: &str) -> Result<Option<AtomicValue>> {
    match seq.len() {
        0 => Ok(None),
        1 => Ok(seq.first().map(Item::atomize)),
        n => Err(Error::new("XPTY0004", format!("{what} requires a single item, got a sequence of {n} items"))),
    }
}

impl<'a> Evaluator<'a> {
    pub(crate) fn new(env: &'a Environment<'a>, slots: usize) -> Self {
        Self { env, locals: vec![Sequence::empty(); slots], depth: 0 }
    }

    pub(crate) fn eval(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        self.depth += 1;
        if self.depth > self.env.limits.max_depth {
            self.depth -= 1;
            return Err(
                Error::limit(format!("evaluation depth exceeds {}", self.env.limits.max_depth)).with_span(ir.span)
            );
        }
        let result = self.eval_inner(ir, focus).map_err(|e| e.with_span(ir.span));
        self.depth -= 1;
        result
    }

    fn ebv(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<bool> {
        self.eval(ir, focus)?.effective_boolean_value()
    }

    fn set_local(&mut self, slot: usize, value: Sequence) {
        if slot >= self.locals.len() {
            self.locals.resize(slot + 1, Sequence::empty());
        }
        self.locals[slot] = value;
    }

    fn check_length(&self, len: usize) -> Result<()> {
        self.env.limits.check_sequence_length(len)
    }

    fn eval_inner(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        use IrKind::*;
        match &ir.kind {
            Const(value) => Ok(value.clone()),
            LocalVar { slot, .. } => Ok(self.locals.get(*slot).cloned().unwrap_or_default()),
            ExternalVar { index, name } => self
                .env
                .externals
                .get(*index)
                .cloned()
                .ok_or_else(|| Error::new("XPDY0002", format!("no value supplied for external variable ${name}"))),
            ContextItem => focus
                .map(|f| pegnix_xdm::Sequence::one(f.item.clone()))
                .ok_or_else(|| Error::new("XPDY0002", "the context item is absent")),
            Root => self.root(focus),
            Sequence(items) => {
                let mut out = Vec::new();
                for item in items {
                    out.extend(self.eval(item, focus)?.iter().cloned());
                    self.check_length(out.len())?;
                }
                Ok(pegnix_xdm::Sequence::from_vec(out))
            }
            Call { function, args } => self.call(function, args, focus),
            Filter { base, predicate } => {
                let items = self.eval(base, focus)?.to_vec();
                Ok(pegnix_xdm::Sequence::from_vec(self.apply_predicate(items, predicate)?))
            }
            Step { axis, test, predicates } => self.step(*axis, test, predicates, focus),
            Path { lhs, rhs } => self.path(lhs, rhs, focus),
            SimpleMap { lhs, rhs } => {
                let input = self.eval(lhs, focus)?;
                let size = input.len();
                let mut out = Vec::new();
                for (i, item) in input.iter().enumerate() {
                    let f = Focus { item: item.clone(), position: i + 1, size };
                    out.extend(self.eval(rhs, Some(&f))?.iter().cloned());
                    self.check_length(out.len())?;
                }
                Ok(pegnix_xdm::Sequence::from_vec(out))
            }
            Or(a, b) => Ok(pegnix_xdm::Sequence::from(self.ebv(a, focus)? || self.ebv(b, focus)?)),
            And(a, b) => Ok(pegnix_xdm::Sequence::from(self.ebv(a, focus)? && self.ebv(b, focus)?)),
            GeneralCompare(op, a, b) => {
                let l = self.eval(a, focus)?;
                let r = self.eval(b, focus)?;
                Ok(pegnix_xdm::Sequence::from(compare::general(*op, &l, &r)?))
            }
            ValueCompare(op, a, b) => {
                let l = self.eval(a, focus)?;
                let r = self.eval(b, focus)?;
                compare::value(*op, &l, &r)
            }
            NodeCompare(op, a, b) => {
                let l = self.eval(a, focus)?;
                let r = self.eval(b, focus)?;
                compare::node(*op, &l, &r)
            }
            Concat(a, b) => {
                let mut s = String::new();
                for operand in [a, b] {
                    if let Some(v) = single_atomic(self.eval(operand, focus)?, "the || operator")? {
                        s.push_str(&v.string_value());
                    }
                }
                self.env.limits.check_string_length(s.len())?;
                Ok(pegnix_xdm::Sequence::from(AtomicValue::string(s)))
            }
            Range(a, b) => self.range(a, b, focus),
            Arithmetic(op, a, b) => {
                let l = single_atomic(self.eval(a, focus)?, "an arithmetic operator")?;
                let r = single_atomic(self.eval(b, focus)?, "an arithmetic operator")?;
                match (l, r) {
                    (Some(l), Some(r)) => Ok(pegnix_xdm::Sequence::from(arithmetic(*op, &l, &r)?)),
                    _ => Ok(pegnix_xdm::Sequence::empty()),
                }
            }
            Set(op, a, b) => {
                let l = self.eval(a, focus)?;
                let r = self.eval(b, focus)?;
                path::set_operation(*op, &l, &r)
            }
            Unary { negate: neg, operand } => {
                let Some(v) = single_atomic(self.eval(operand, focus)?, "a unary operator")? else {
                    return Ok(pegnix_xdm::Sequence::empty());
                };
                let result = if *neg {
                    negate(&v)?
                } else {
                    // Unary plus: like `0 + $v` but preserving the type.
                    let v = match v {
                        AtomicValue::UntypedAtomic(s) => pegnix_xdm::atomic::cast_from_str(&s, AtomicType::Double)?,
                        other => other,
                    };
                    if !v.is_numeric() {
                        return Err(Error::new(
                            "XPTY0004",
                            format!("unary plus is not defined for xs:{}", v.atomic_type().local_name()),
                        ));
                    }
                    v
                };
                Ok(pegnix_xdm::Sequence::from(result))
            }
            If { condition, then_branch, else_branch } => {
                if self.ebv(condition, focus)? {
                    self.eval(then_branch, focus)
                } else {
                    self.eval(else_branch, focus)
                }
            }
            For { slot, input, body } => {
                let input = self.eval(input, focus)?;
                let mut out = Vec::new();
                for item in input.iter() {
                    self.set_local(*slot, pegnix_xdm::Sequence::one(item.clone()));
                    out.extend(self.eval(body, focus)?.iter().cloned());
                    self.check_length(out.len())?;
                }
                Ok(pegnix_xdm::Sequence::from_vec(out))
            }
            Let { slot, value, body } => {
                let v = self.eval(value, focus)?;
                self.set_local(*slot, v);
                self.eval(body, focus)
            }
            Quantified { every, slot, input, body } => {
                let input = self.eval(input, focus)?;
                for item in input.iter() {
                    self.set_local(*slot, pegnix_xdm::Sequence::one(item.clone()));
                    let satisfied = self.ebv(body, focus)?;
                    if satisfied != *every {
                        return Ok(pegnix_xdm::Sequence::from(satisfied));
                    }
                }
                Ok(pegnix_xdm::Sequence::from(*every))
            }
            InstanceOf { expr, ty } => Ok(pegnix_xdm::Sequence::from(ty.matches(&self.eval(expr, focus)?))),
            TreatAs { expr, ty } => {
                let v = self.eval(expr, focus)?;
                if ty.matches(&v) {
                    Ok(v)
                } else {
                    Err(Error::new("XPDY0050", format!("the value does not match the required type {ty}")))
                }
            }
            Cast { expr, target, optional } => {
                let v = self.eval(expr, focus)?;
                self.cast(v, *target, *optional)
            }
            Castable { expr, target, optional } => {
                let v = self.eval(expr, focus)?;
                Ok(pegnix_xdm::Sequence::from(self.cast(v, *target, *optional).is_ok()))
            }
        }
    }

    fn root(&self, focus: Option<&Focus>) -> Result<Sequence> {
        let focus = focus.ok_or_else(|| Error::new("XPDY0002", "the context item is absent"))?;
        let node =
            focus.item.as_node().ok_or_else(|| Error::new("XPTY0020", "the context item for '/' is not a node"))?;
        let root = node.root();
        if root.kind() != pegnix_xdm::NodeKind::Document {
            return Err(Error::new(
                "XPDY0050",
                "the root of the tree containing the context node is not a document node",
            ));
        }
        Ok(Sequence::from(root))
    }

    fn range(&mut self, a: &Ir, b: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        let from = self.range_bound(a, focus)?;
        let to = self.range_bound(b, focus)?;
        let (Some(from), Some(to)) = (from, to) else {
            return Ok(Sequence::empty());
        };
        if from > to {
            return Ok(Sequence::empty());
        }
        let len = to.checked_sub(from).and_then(|d| d.checked_add(1)).and_then(|n| usize::try_from(n).ok());
        let len = len.ok_or_else(|| Error::limit("range is too large"))?;
        self.check_length(len)?;
        Ok((from..=to).map(|i| Item::Atomic(AtomicValue::integer(pegnix_xdm::Integer::from_i128(i)))).collect())
    }

    fn range_bound(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<i128>> {
        let Some(v) = single_atomic(self.eval(ir, focus)?, "a range expression")? else {
            return Ok(None);
        };
        let v = match v {
            AtomicValue::UntypedAtomic(s) => pegnix_xdm::atomic::cast_from_str(&s, AtomicType::Integer)?,
            other => other,
        };
        match v {
            AtomicValue::Integer(i, _) => Ok(i.to_i128()),
            other => Err(Error::new(
                "XPTY0004",
                format!("range operands must be xs:integer, got xs:{}", other.atomic_type().local_name()),
            )),
        }
    }

    fn cast(&self, value: Sequence, target: AtomicType, optional: bool) -> Result<Sequence> {
        let v = single_atomic(value, "a cast expression")?;
        let Some(v) = v else {
            return if optional {
                Ok(Sequence::empty())
            } else {
                Err(Error::new("XPTY0004", "cannot cast an empty sequence (use '?' to allow it)"))
            };
        };
        if target == AtomicType::QName {
            if let AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) = &v {
                let resolve = |prefix: Option<&str>| match prefix {
                    Some(p) => self.env.namespaces.get(p).cloned(),
                    None => self.env.default_element_namespace.map(str::to_owned),
                };
                return cast_string_to_qname(s, &resolve).map(Sequence::from);
            }
        }
        Ok(Sequence::from(cast(&v, target)?))
    }
}
