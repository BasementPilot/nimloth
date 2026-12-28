//! The executable intermediate representation.
//!
//! The IR is the AST after static analysis: variables are resolved to slot
//! indices, function calls to registry entries, constructor functions to
//! casts, and constant subexpressions are folded. It is immutable and can
//! be shared between threads and evaluations.

use std::sync::{Arc, OnceLock};

use nimloth_functions::FunctionDefinition;
use nimloth_xdm::atomic::{ArithmeticOp, ComparisonOp};
use nimloth_xdm::node::Axis;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{Error, Origin, Sequence, Span};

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

/// How an operand is converted in the mode for XPath 1.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Compatibility {
    /// Only the first item is kept.
    First,
    /// The first item as a string.
    String,
    /// The first item as an `xs:double`.
    Number,
}

/// Node-set operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SetOp {
    Union,
    Intersect,
    Except,
}

/// The key of a lookup.
#[derive(Debug)]
pub(crate) enum LookupKey {
    Name(Arc<str>),
    Integer(nimloth_xdm::Integer),
    Expr(Box<Ir>),
    Wildcard,
}

/// One comparison of a key: something of a node with a value that does not depend on it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bound {
    /// The operator with the key on its left. Never `!=`.
    pub op: ComparisonOp,
    /// The key is on the right.
    pub swapped: bool,
    /// The comparison is an error for more than one value.
    pub single: bool,
    /// The rules of XPath 1.0 apply, which differ for booleans.
    pub compatible: bool,
}

/// A step whose first predicate compares a key, or two with `and` or `or`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StepKey {
    /// Tells the step from all others.
    pub id: u64,
    pub first: Bound,
    /// Both operators are for an order, and both conditions have to hold; or both are `=`,
    /// and one of the conditions has to hold.
    pub second: Option<Bound>,
    /// The path in front of the step always leads from the same start to the same nodes, so
    /// that one index can have those of all of them.
    pub whole: bool,
}

/// Conditions that the items of a loop have to satisfy to be of use. An index of
/// the input can find them. The conditions are also in the body, so these are no children for
/// other passes.
#[derive(Debug)]
pub(crate) struct Lookup {
    pub key: StepKey,
    pub first: Sides,
    pub second: Option<Sides>,
}

/// What a lookup compares.
#[derive(Debug)]
pub(crate) struct Sides {
    /// Goes down from the item, which is the context item.
    pub own: Ir,
    /// Has the focus of the loop.
    pub other: Ir,
}

/// The compiled form of an inline function expression; shared by every
/// closure created from it.
#[derive(Debug)]
pub(crate) struct InlineFunctionDef {
    pub params: Vec<SequenceType>,
    pub result: SequenceType,
    pub body: Ir,
    /// Local variable slots of the body's frame (parameters first).
    pub slots: usize,
    /// What it is written in, for the places of its errors.
    pub text: Arc<SourceText>,
}

/// The text of an expression, and where that is in a program, if the program has said it.
#[derive(Debug)]
pub(crate) struct SourceText {
    pub text: Arc<str>,
    pub origin: OnceLock<Arc<Origin>>,
}

impl SourceText {
    /// Adds the place of an error, if it has none yet.
    pub fn locate(&self, error: Error) -> Error {
        let error = error.locate(&self.text);
        match self.origin.get() {
            Some(origin) => error.with_origin(origin),
            None => error,
        }
    }
}

#[derive(Debug)]
pub(crate) enum IrKind {
    /// An expression of XQuery.
    Query(Box<super::query::QueryIr>),
    /// A reference to a focus-dependent built-in function: the focus is
    /// captured when the reference is evaluated.
    FocusFunctionRef {
        function: Arc<FunctionDefinition>,
        arity: usize,
    },
    /// Creates a closure; `captures` are evaluated in the enclosing frame
    /// and stored in the given slots of the function's frame.
    InlineFunction {
        def: Arc<InlineFunctionDef>,
        captures: Vec<(Ir, usize)>,
    },
    /// Calls a function item; `None` arguments are placeholders.
    DynamicCall {
        function: Box<Ir>,
        args: Vec<Option<Ir>>,
    },
    MapConstructor(Vec<(Ir, Ir)>),
    ArrayConstructor {
        square: bool,
        members: Vec<Ir>,
    },
    /// `base?key`, or the unary lookup on the context item.
    Lookup {
        base: Option<Box<Ir>>,
        key: LookupKey,
    },
    Const(Box<Sequence>),
    /// A conversion of XPath 1.0.
    Compatible(Compatibility, Box<Ir>),
    /// A general comparison with the rules of XPath 1.0.
    CompatibleCompare(ComparisonOp, Box<Ir>, Box<Ir>),
    LocalVar {
        slot: usize,
        name: nimloth_xdm::QName,
    },
    ExternalVar {
        index: usize,
        name: nimloth_xdm::QName,
    },
    ContextItem,
    Root,
    Sequence(Vec<Ir>),
    Call {
        function: Arc<FunctionDefinition>,
        args: Vec<Ir>,
    },
    Filter {
        base: Box<Ir>,
        predicate: Box<Ir>,
        /// For an index of the nodes, if the base is a variable and the predicate suits one.
        key: Option<StepKey>,
    },
    /// A predicate that repeats a condition from elsewhere. An index may leave out the
    /// items that do not satisfy it; without one it is true for all.
    Hint(Box<Ir>),
    Step {
        axis: Axis,
        test: Box<NodeTest>,
        predicates: Vec<Ir>,
        /// For an index of the nodes, if the first predicate suits one.
        key: Option<StepKey>,
    },
    Path {
        lhs: Box<Ir>,
        rhs: Box<Ir>,
    },
    SimpleMap {
        lhs: Box<Ir>,
        rhs: Box<Ir>,
    },
    Or(Box<Ir>, Box<Ir>),
    And(Box<Ir>, Box<Ir>),
    GeneralCompare(ComparisonOp, Box<Ir>, Box<Ir>),
    ValueCompare(ComparisonOp, Box<Ir>, Box<Ir>),
    NodeCompare(NodeComparison, Box<Ir>, Box<Ir>),
    Concat(Box<Ir>, Box<Ir>),
    Range(Box<Ir>, Box<Ir>),
    Arithmetic(ArithmeticOp, Box<Ir>, Box<Ir>),
    /// A long calculation from left to right: each of `links` is applied to the value before it, which
    /// it finds in the slot.
    Calculation {
        first: Box<Ir>,
        slot: usize,
        links: Vec<Ir>,
    },
    Set(SetOp, Box<Ir>, Box<Ir>),
    Unary {
        negate: bool,
        operand: Box<Ir>,
    },
    If {
        condition: Box<Ir>,
        then_branch: Box<Ir>,
        else_branch: Box<Ir>,
    },
    For {
        slot: usize,
        input: Box<Ir>,
        body: Box<Ir>,
        lookup: Option<Box<Lookup>>,
    },
    Let {
        slot: usize,
        value: Box<Ir>,
        body: Box<Ir>,
    },
    Quantified {
        every: bool,
        slot: usize,
        input: Box<Ir>,
        body: Box<Ir>,
        lookup: Option<Box<Lookup>>,
    },
    InstanceOf {
        expr: Box<Ir>,
        ty: Box<SequenceType>,
    },
    TreatAs {
        expr: Box<Ir>,
        ty: Box<SequenceType>,
    },
    Cast {
        expr: Box<Ir>,
        target: CastTarget,
        optional: bool,
    },
    Castable {
        expr: Box<Ir>,
        target: CastTarget,
        optional: bool,
    },
}

impl Ir {
    pub fn new(kind: IrKind, span: Span) -> Self {
        Self { kind, span, ty: StaticType::any() }
    }

    /// The direct children, used by generic passes (folding, explain).
    pub fn children(&self) -> Vec<&Ir> {
        use IrKind::*;
        match &self.kind {
            Const(_) | LocalVar { .. } | ExternalVar { .. } | ContextItem | Root | FocusFunctionRef { .. } => {
                Vec::new()
            }
            Query(query) => query.children(),
            // The function body runs in its own frame and focus; only the
            // captured expressions belong to this frame.
            InlineFunction { captures, .. } => captures.iter().map(|(ir, _)| ir).collect(),
            DynamicCall { function, args } => std::iter::once(&**function).chain(args.iter().flatten()).collect(),
            MapConstructor(entries) => entries.iter().flat_map(|(k, v)| [k, v]).collect(),
            ArrayConstructor { members, .. } => members.iter().collect(),
            Lookup { base, key } => {
                let mut out: Vec<&Ir> = base.iter().map(|b| &**b).collect();
                if let LookupKey::Expr(e) = key {
                    out.push(e);
                }
                out
            }
            Sequence(items) => items.iter().collect(),
            Call { args, .. } => args.iter().collect(),
            Step { predicates, .. } => predicates.iter().collect(),
            Filter { base, predicate, .. } => vec![base, predicate],
            Path { lhs, rhs } | SimpleMap { lhs, rhs } => vec![lhs, rhs],
            Or(a, b)
            | And(a, b)
            | GeneralCompare(_, a, b)
            | CompatibleCompare(_, a, b)
            | ValueCompare(_, a, b)
            | NodeCompare(_, a, b)
            | Concat(a, b)
            | Range(a, b)
            | Arithmetic(_, a, b)
            | Set(_, a, b) => vec![a, b],
            Calculation { first, links, .. } => std::iter::once(&**first).chain(links).collect(),
            Unary { operand, .. } | Compatible(_, operand) | Hint(operand) => vec![operand],
            If { condition, then_branch, else_branch } => vec![condition, then_branch, else_branch],
            For { input, body, .. } | Quantified { input, body, .. } => vec![input, body],
            Let { value, body, .. } => vec![value, body],
            InstanceOf { expr, .. } | TreatAs { expr, .. } | Cast { expr, .. } | Castable { expr, .. } => vec![expr],
        }
    }

    /// What is evaluated if the value of the expression is not kept.
    pub fn unkept(&self) -> &Ir {
        match &self.kind {
            IrKind::Query(query) => match &**query {
                super::query::QueryIr::Kept { expr, .. } => expr,
                _ => self,
            },
            _ => self,
        }
    }

    pub fn as_const(&self) -> Option<&Sequence> {
        match &self.kind {
            IrKind::Const(s) => Some(&**s),
            _ => None,
        }
    }
}
