//! The abstract syntax tree produced by the parser.
//!
//! Names are already resolved to expanded QNames. What only XQuery has is in
//! [`query`].

pub mod query;

use std::sync::Arc;

use nimloth_xdm::atomic::{ArithmeticOp, ComparisonOp};
use nimloth_xdm::node::Axis;
use nimloth_xdm::types::{KindTest, SequenceType};
use nimloth_xdm::{AtomicType, Decimal, Integer, QName, SchemaType, Span};

/// An expression with its source span.
#[derive(Clone, Debug)]
pub struct Expr {
    /// The expression.
    pub kind: ExprKind,
    /// Its location in the source.
    pub span: Span,
}

impl Expr {
    /// Creates an expression.
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }
}

/// A node test of an axis step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeTest {
    /// A kind test such as `text()`.
    Kind(KindTest),
    /// An exact expanded name.
    Name(QName),
    /// `*`
    AnyName,
    /// `prefix:*` or `Q{uri}*` (`None` means no namespace).
    Namespace(Option<Arc<str>>),
    /// `*:local`
    LocalName(Arc<str>),
}

impl NodeTest {
    /// Whether the test selects `node` on `axis`.
    pub fn selects(&self, axis: Axis, node: &nimloth_xdm::Node) -> bool {
        crate::eval::path::matches(self, axis, node)
    }
}

/// The target type of a cast (XPath 3.1 §3.14.2: a generalized atomic type
/// or a union type).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CastTarget {
    /// A built-in atomic type.
    Atomic(AtomicType),
    /// The union type `xs:numeric` (members xs:double, xs:float, xs:decimal).
    Numeric,
    /// The union type `xs:error`, which has no members.
    Error,
    /// A built-in list type (`xs:NMTOKENS`, `xs:IDREFS`, `xs:ENTITIES`)
    /// with the given item type.
    List(AtomicType),
    /// A user-defined simple type.
    Schema(Arc<SchemaType>),
}

impl CastTarget {
    /// The target's name, e.g. `xs:integer`.
    pub fn name(&self) -> String {
        match self {
            CastTarget::Atomic(t) => format!("xs:{}", t.local_name()),
            CastTarget::Schema(t) => t.describe(),
            CastTarget::Numeric => "xs:numeric".to_owned(),
            CastTarget::Error => "xs:error".to_owned(),
            CastTarget::List(item) => format!("xs:{}S", item.local_name()),
        }
    }
}

/// A binary operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    /// `or`
    Or,
    /// `and`
    And,
    /// A general comparison (`=`, `<`, ...).
    General(ComparisonOp),
    /// A value comparison (`eq`, `lt`, ...).
    Value(ComparisonOp),
    /// `is`
    Is,
    /// `<<`
    Precedes,
    /// `>>`
    Follows,
    /// `||`
    Concat,
    /// `to`
    Range,
    /// An arithmetic operator.
    Arithmetic(ArithmeticOp),
    /// `union` / `|`
    Union,
    /// `intersect`
    Intersect,
    /// `except`
    Except,
}

/// The key of a lookup (`?name`, `?1`, `?(expr)`, `?*`).
#[derive(Clone, Debug)]
pub enum KeySpecifier {
    /// An NCName key: a string key for maps.
    Name(Arc<str>),
    /// An integer key.
    Integer(Integer),
    /// A parenthesized expression.
    Expr(Box<Expr>),
    /// `*`: all values.
    Wildcard,
}

/// A parameter of an inline function.
#[derive(Clone, Debug)]
pub struct Param {
    /// The parameter name.
    pub name: QName,
    /// The declared type (`item()*` when absent).
    pub ty: Option<SequenceType>,
}

/// Expression kinds.
#[derive(Clone, Debug)]
pub enum ExprKind {
    /// `name#arity`
    NamedFunctionRef {
        /// The function name.
        name: Box<QName>,
        /// The arity.
        arity: usize,
    },
    /// `function($a as T) as R { body }`
    InlineFunction {
        /// Parameters.
        params: Vec<Param>,
        /// Declared result type.
        result: Option<Box<SequenceType>>,
        /// The body (an empty body is the empty sequence).
        body: Box<Expr>,
    },
    /// `f(args)` where `f` is an expression; `None` arguments are `?`
    /// placeholders (partial application).
    DynamicCall {
        /// The function expression.
        function: Box<Expr>,
        /// Arguments.
        args: Vec<Option<Expr>>,
    },
    /// A static function call with `?` placeholders.
    PartialCall {
        /// The function name.
        name: Box<QName>,
        /// Arguments; `None` for placeholders.
        args: Vec<Option<Expr>>,
        /// The place without what is in front of the name.
        at: Span,
    },
    /// `map { k : v, ... }`
    MapConstructor(Vec<(Expr, Expr)>),
    /// `[a, b]` (each expression is one member).
    SquareArray(Vec<Expr>),
    /// `array { e }` (each item of `e` is one member).
    CurlyArray(Box<Expr>),
    /// `base?key`; `None` base is the unary lookup on the context item.
    Lookup {
        /// The looked-up expression (`None` for unary lookup).
        base: Option<Box<Expr>>,
        /// The key.
        key: KeySpecifier,
    },
    /// Integer literal.
    Integer(Integer),
    /// Decimal literal.
    Decimal(Decimal),
    /// Double literal.
    Double(f64),
    /// String literal.
    String(Arc<str>),
    /// `$name`
    VarRef(QName),
    /// `.`
    ContextItem,
    /// `(a, b, ...)`; the empty sequence is `Sequence([])`.
    Sequence(Vec<Expr>),
    /// A static function call.
    FunctionCall {
        /// The function name.
        name: Box<QName>,
        /// The arguments.
        args: Vec<Expr>,
        /// The place without what is in front of the name, which is the first argument in `a => f()`.
        at: Span,
    },
    /// A predicate applied to a non-step expression.
    Filter {
        /// The filtered expression.
        base: Box<Expr>,
        /// The predicate.
        predicate: Box<Expr>,
    },
    /// An axis step with its predicates.
    Step {
        /// The axis.
        axis: Axis,
        /// The node test.
        test: Box<NodeTest>,
        /// Predicates, evaluated in axis order.
        predicates: Vec<Expr>,
    },
    /// The root of the tree containing the context node (`/`).
    Root,
    /// `lhs/rhs`
    Path {
        /// Left operand.
        lhs: Box<Expr>,
        /// Right operand.
        rhs: Box<Expr>,
    },
    /// `lhs!rhs`
    SimpleMap {
        /// Left operand.
        lhs: Box<Expr>,
        /// Right operand.
        rhs: Box<Expr>,
    },
    /// A binary operator.
    Binary {
        /// The operator.
        op: BinaryOp,
        /// Left operand.
        lhs: Box<Expr>,
        /// Right operand.
        rhs: Box<Expr>,
    },
    /// A long calculation from left to right, such as `a + b - c + d`. Short ones are nested
    /// [`ExprKind::Binary`] expressions.
    Calculation {
        /// The first operand.
        first: Box<Expr>,
        /// What follows: each operator is applied to the result so far.
        rest: Vec<(ArithmeticOp, Expr)>,
    },
    /// Unary `-` (`negate = true`) or `+`.
    Unary {
        /// Whether this is a minus.
        negate: bool,
        /// The operand.
        operand: Box<Expr>,
    },
    /// `if (c) then a else b`
    If {
        /// The condition.
        condition: Box<Expr>,
        /// The then branch.
        then_branch: Box<Expr>,
        /// The else branch.
        else_branch: Box<Expr>,
    },
    /// `for $var in input return body` (one binding).
    For {
        /// The variable.
        var: Box<QName>,
        /// The binding sequence.
        input: Box<Expr>,
        /// The return expression.
        body: Box<Expr>,
    },
    /// `let $var := value return body` (one binding).
    Let {
        /// The variable.
        var: Box<QName>,
        /// The bound value.
        value: Box<Expr>,
        /// The return expression.
        body: Box<Expr>,
    },
    /// `some`/`every $var in input satisfies body` (one binding).
    Quantified {
        /// `true` for `every`.
        every: bool,
        /// The variable.
        var: Box<QName>,
        /// The binding sequence.
        input: Box<Expr>,
        /// The test expression.
        body: Box<Expr>,
    },
    /// `expr instance of type`
    InstanceOf {
        /// The operand.
        expr: Box<Expr>,
        /// The tested type.
        ty: Box<SequenceType>,
    },
    /// `expr treat as type`
    TreatAs {
        /// The operand.
        expr: Box<Expr>,
        /// The asserted type.
        ty: Box<SequenceType>,
    },
    /// `expr cast as type?`
    CastAs {
        /// The operand.
        expr: Box<Expr>,
        /// The target type.
        target: CastTarget,
        /// Whether `?` allows the empty sequence.
        optional: bool,
    },
    /// An expression of XQuery.
    Query(Box<query::QueryExpr>),
    /// `expr castable as type?`
    CastableAs {
        /// The operand.
        expr: Box<Expr>,
        /// The target type.
        target: CastTarget,
        /// Whether `?` allows the empty sequence.
        optional: bool,
    },
}
