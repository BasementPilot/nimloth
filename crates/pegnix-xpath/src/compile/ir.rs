//! The executable intermediate representation.
//!
//! The IR is the AST after static analysis: variables are resolved to slot
//! indices, function calls to registry entries, constructor functions to
//! casts, and constant subexpressions are folded. It is immutable and can
//! be shared between threads and evaluations.

use std::sync::Arc;

use pegnix_functions::FunctionDefinition;
use pegnix_xdm::atomic::{ArithmeticOp, ComparisonOp};
use pegnix_xdm::node::Axis;
use pegnix_xdm::types::SequenceType;
use pegnix_xdm::{Sequence, Span};

use super::types::StaticType;
use crate::ast::{CastTarget, NodeTest};

/// A compiled expression node.
#[derive(Debug)]
pub(crate) struct Ir {
    pub kind: IrKind,
    pub span: Span,
    /// The inferred static type (filled in by the inference pass).
    pub ty: StaticType,
}

/// Node comparison operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NodeComparison {
    Is,
    Precedes,
    Follows,
}

/// Node-set operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SetOp {
    Union,
    Intersect,
    Except,
}

#[derive(Debug)]
pub(crate) enum IrKind {
    Const(Sequence),
    LocalVar { slot: usize, name: pegnix_xdm::QName },
    ExternalVar { index: usize, name: pegnix_xdm::QName },
    ContextItem,
    Root,
    Sequence(Vec<Ir>),
    Call { function: Arc<FunctionDefinition>, args: Vec<Ir> },
    Filter { base: Box<Ir>, predicate: Box<Ir> },
    Step { axis: Axis, test: NodeTest, predicates: Vec<Ir> },
    Path { lhs: Box<Ir>, rhs: Box<Ir> },
    SimpleMap { lhs: Box<Ir>, rhs: Box<Ir> },
    Or(Box<Ir>, Box<Ir>),
    And(Box<Ir>, Box<Ir>),
    GeneralCompare(ComparisonOp, Box<Ir>, Box<Ir>),
    ValueCompare(ComparisonOp, Box<Ir>, Box<Ir>),
    NodeCompare(NodeComparison, Box<Ir>, Box<Ir>),
    Concat(Box<Ir>, Box<Ir>),
    Range(Box<Ir>, Box<Ir>),
    Arithmetic(ArithmeticOp, Box<Ir>, Box<Ir>),
    Set(SetOp, Box<Ir>, Box<Ir>),
    Unary { negate: bool, operand: Box<Ir> },
    If { condition: Box<Ir>, then_branch: Box<Ir>, else_branch: Box<Ir> },
    For { slot: usize, input: Box<Ir>, body: Box<Ir> },
    Let { slot: usize, value: Box<Ir>, body: Box<Ir> },
    Quantified { every: bool, slot: usize, input: Box<Ir>, body: Box<Ir> },
    InstanceOf { expr: Box<Ir>, ty: SequenceType },
    TreatAs { expr: Box<Ir>, ty: SequenceType },
    Cast { expr: Box<Ir>, target: CastTarget, optional: bool },
    Castable { expr: Box<Ir>, target: CastTarget, optional: bool },
}

impl Ir {
    pub fn new(kind: IrKind, span: Span) -> Self {
        Self { kind, span, ty: StaticType::any() }
    }

    /// The direct children, used by generic passes (folding, explain).
    pub fn children(&self) -> Vec<&Ir> {
        use IrKind::*;
        match &self.kind {
            Const(_) | LocalVar { .. } | ExternalVar { .. } | ContextItem | Root => Vec::new(),
            Sequence(items) => items.iter().collect(),
            Call { args, .. } => args.iter().collect(),
            Step { predicates, .. } => predicates.iter().collect(),
            Filter { base, predicate } => vec![base, predicate],
            Path { lhs, rhs } | SimpleMap { lhs, rhs } => vec![lhs, rhs],
            Or(a, b)
            | And(a, b)
            | GeneralCompare(_, a, b)
            | ValueCompare(_, a, b)
            | NodeCompare(_, a, b)
            | Concat(a, b)
            | Range(a, b)
            | Arithmetic(_, a, b)
            | Set(_, a, b) => vec![a, b],
            Unary { operand, .. } => vec![operand],
            If { condition, then_branch, else_branch } => vec![condition, then_branch, else_branch],
            For { input, body, .. } | Quantified { input, body, .. } => vec![input, body],
            Let { value, body, .. } => vec![value, body],
            InstanceOf { expr, .. } | TreatAs { expr, .. } | Cast { expr, .. } | Castable { expr, .. } => vec![expr],
        }
    }

    pub fn as_const(&self) -> Option<&Sequence> {
        match &self.kind {
            IrKind::Const(s) => Some(s),
            _ => None,
        }
    }
}
