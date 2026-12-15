//! Static analysis: AST → IR.
//!
//! Resolves variables to slots, function calls to library entries and
//! constructor functions (`xs:integer(...)`) to casts, raises the required
//! static errors (`XPST0008`, `XPST0017`, ...), and folds constant
//! subexpressions.

mod explain;
mod fold;
pub(crate) mod ir;

use pegnix_xdm::{AtomicType, AtomicValue, Error, QName, Result, Sequence, namespaces};

use crate::ast::{BinaryOp, CastTarget, Expr, ExprKind};
use crate::static_context::StaticContext;
pub(crate) use explain::explain;
use ir::{Ir, IrKind, NodeComparison, SetOp};

/// Maximum depth of the expression tree accepted by the compiler.
const MAX_DEPTH: usize = 400;

/// The result of compilation.
pub(crate) struct Compiled {
    pub ir: Ir,
    /// External variables referenced by the expression, by index.
    pub externals: Vec<QName>,
    /// Number of local variable slots needed at run time.
    pub slots: usize,
}

pub(crate) fn compile(expr: &Expr, context: &StaticContext) -> Result<Compiled> {
    let guard = pegnix_xdm::stack::StackGuard::new(context.max_stack_bytes());
    let mut compiler = Compiler { context, scopes: Vec::new(), slots: 0, externals: Vec::new(), depth: 0, guard };
    let ir = compiler.compile(expr)?;
    Ok(Compiled { ir, externals: compiler.externals, slots: compiler.slots })
}

struct Compiler<'a> {
    context: &'a StaticContext,
    scopes: Vec<QName>,
    slots: usize,
    externals: Vec<QName>,
    depth: usize,
    guard: pegnix_xdm::stack::StackGuard,
}

fn boxed(ir: Ir) -> Box<Ir> {
    Box::new(ir)
}

impl Compiler<'_> {
    fn compile(&mut self, expr: &Expr) -> Result<Ir> {
        self.depth += 1;
        if self.depth > MAX_DEPTH || self.guard.exhausted() {
            return Err(Error::limit(format!("expression tree deeper than {MAX_DEPTH} levels")).with_span(expr.span));
        }
        let ir = self.compile_inner(expr).map_err(|e| e.with_span(expr.span));
        self.depth -= 1;
        Ok(fold::fold(ir?, self.context))
    }

    fn bind<T>(&mut self, var: &QName, f: impl FnOnce(&mut Self, usize) -> Result<T>) -> Result<T> {
        self.scopes.push(var.clone());
        let slot = self.scopes.len() - 1;
        self.slots = self.slots.max(self.scopes.len());
        let result = f(self, slot);
        self.scopes.pop();
        result
    }

    /// Dispatches on the expression kind. The work is done in small helper
    /// methods so that this frame, which is on the stack once per nesting
    /// level, stays small.
    fn compile_inner(&mut self, expr: &Expr) -> Result<Ir> {
        let kind = match &expr.kind {
            ExprKind::Binary { op, lhs, rhs } => self.binary(*op, lhs, rhs)?,
            ExprKind::For { .. } | ExprKind::Let { .. } | ExprKind::Quantified { .. } => self.binding(expr)?,
            ExprKind::InstanceOf { .. }
            | ExprKind::TreatAs { .. }
            | ExprKind::CastAs { .. }
            | ExprKind::CastableAs { .. } => self.typed(expr)?,
            ExprKind::Filter { .. } | ExprKind::Path { .. } | ExprKind::SimpleMap { .. } => self.pair(expr)?,
            ExprKind::FunctionCall { name, args } => self.function_call(name, args)?,
            _ => self.other(expr)?,
        };
        Ok(Ir::new(kind, expr.span))
    }

    fn other(&mut self, expr: &Expr) -> Result<IrKind> {
        Ok(match &expr.kind {
            ExprKind::Integer(i) => IrKind::Const(Sequence::from(AtomicValue::integer(i.clone()))),
            ExprKind::Decimal(d) => IrKind::Const(Sequence::from(AtomicValue::Decimal(d.clone()))),
            ExprKind::Double(d) => IrKind::Const(Sequence::from(AtomicValue::Double(*d))),
            ExprKind::String(s) => IrKind::Const(Sequence::from(AtomicValue::string(s.clone()))),
            ExprKind::ContextItem => IrKind::ContextItem,
            ExprKind::Root => IrKind::Root,
            ExprKind::VarRef(name) => self.variable(name)?,
            ExprKind::Sequence(items) => {
                IrKind::Sequence(items.iter().map(|e| self.compile(e)).collect::<Result<_>>()?)
            }
            ExprKind::Step { axis, test, predicates } => IrKind::Step {
                axis: *axis,
                test: (**test).clone(),
                predicates: predicates.iter().map(|p| self.compile(p)).collect::<Result<_>>()?,
            },
            ExprKind::Unary { negate, operand } => {
                IrKind::Unary { negate: *negate, operand: boxed(self.compile(operand)?) }
            }
            ExprKind::If { condition, then_branch, else_branch } => IrKind::If {
                condition: boxed(self.compile(condition)?),
                then_branch: boxed(self.compile(then_branch)?),
                else_branch: boxed(self.compile(else_branch)?),
            },
            _ => return Err(Error::new("XPST0003", "internal error: unexpected expression kind")),
        })
    }

    fn pair(&mut self, expr: &Expr) -> Result<IrKind> {
        let (lhs, rhs) = match &expr.kind {
            ExprKind::Filter { base, predicate } => (base, predicate),
            ExprKind::Path { lhs, rhs } | ExprKind::SimpleMap { lhs, rhs } => (lhs, rhs),
            _ => return Err(Error::new("XPST0003", "internal error: unexpected expression kind")),
        };
        let a = boxed(self.compile(lhs)?);
        let b = boxed(self.compile(rhs)?);
        Ok(match &expr.kind {
            ExprKind::Filter { .. } => IrKind::Filter { base: a, predicate: b },
            ExprKind::Path { .. } => descendant_shortcut(a, b),
            _ => IrKind::SimpleMap { lhs: a, rhs: b },
        })
    }

    fn binary(&mut self, op: BinaryOp, lhs: &Expr, rhs: &Expr) -> Result<IrKind> {
        let a = boxed(self.compile(lhs)?);
        let b = boxed(self.compile(rhs)?);
        Ok(match op {
            BinaryOp::Or => IrKind::Or(a, b),
            BinaryOp::And => IrKind::And(a, b),
            BinaryOp::General(op) => IrKind::GeneralCompare(op, a, b),
            BinaryOp::Value(op) => IrKind::ValueCompare(op, a, b),
            BinaryOp::Is => IrKind::NodeCompare(NodeComparison::Is, a, b),
            BinaryOp::Precedes => IrKind::NodeCompare(NodeComparison::Precedes, a, b),
            BinaryOp::Follows => IrKind::NodeCompare(NodeComparison::Follows, a, b),
            BinaryOp::Concat => IrKind::Concat(a, b),
            BinaryOp::Range => IrKind::Range(a, b),
            BinaryOp::Arithmetic(op) => IrKind::Arithmetic(op, a, b),
            BinaryOp::Union => IrKind::Set(SetOp::Union, a, b),
            BinaryOp::Intersect => IrKind::Set(SetOp::Intersect, a, b),
            BinaryOp::Except => IrKind::Set(SetOp::Except, a, b),
        })
    }

    fn binding(&mut self, expr: &Expr) -> Result<IrKind> {
        match &expr.kind {
            ExprKind::For { var, input, body } => {
                let input = boxed(self.compile(input)?);
                self.bind(var, |c, slot| Ok(IrKind::For { slot, input, body: boxed(c.compile(body)?) }))
            }
            ExprKind::Let { var, value, body } => {
                let value = boxed(self.compile(value)?);
                self.bind(var, |c, slot| Ok(IrKind::Let { slot, value, body: boxed(c.compile(body)?) }))
            }
            ExprKind::Quantified { every, var, input, body } => {
                let input = boxed(self.compile(input)?);
                let every = *every;
                self.bind(var, |c, slot| Ok(IrKind::Quantified { every, slot, input, body: boxed(c.compile(body)?) }))
            }
            _ => Err(Error::new("XPST0003", "internal error: unexpected expression kind")),
        }
    }

    fn typed(&mut self, expr: &Expr) -> Result<IrKind> {
        Ok(match &expr.kind {
            ExprKind::InstanceOf { expr, ty } => {
                IrKind::InstanceOf { expr: boxed(self.compile(expr)?), ty: (**ty).clone() }
            }
            ExprKind::TreatAs { expr, ty } => IrKind::TreatAs { expr: boxed(self.compile(expr)?), ty: (**ty).clone() },
            ExprKind::CastAs { expr, target, optional } => {
                IrKind::Cast { expr: boxed(self.compile(expr)?), target: *target, optional: *optional }
            }
            ExprKind::CastableAs { expr, target, optional } => {
                IrKind::Castable { expr: boxed(self.compile(expr)?), target: *target, optional: *optional }
            }
            _ => return Err(Error::new("XPST0003", "internal error: unexpected expression kind")),
        })
    }

    fn variable(&mut self, name: &QName) -> Result<IrKind> {
        if let Some(slot) = self.scopes.iter().rposition(|v| v == name) {
            return Ok(IrKind::LocalVar { slot, name: name.clone() });
        }
        if self.context.variables().contains(name) {
            let index = match self.externals.iter().position(|v| v == name) {
                Some(i) => i,
                None => {
                    self.externals.push(name.clone());
                    self.externals.len() - 1
                }
            };
            return Ok(IrKind::ExternalVar { index, name: name.clone() });
        }
        Err(Error::new("XPST0008", format!("variable ${} is not declared", name.eqname())))
    }

    fn function_call(&mut self, name: &QName, args: &[Expr]) -> Result<IrKind> {
        // Constructor functions for atomic types (§3.18.1.1 of XPath 3.1,
        // F&O §18): xs:T($arg) is equivalent to `$arg cast as xs:T?`.
        if name.namespace() == Some(namespaces::XS) {
            let target = match name.local_name() {
                "numeric" => Some(CastTarget::Numeric),
                "error" => Some(CastTarget::Error),
                "NMTOKENS" => Some(CastTarget::List(AtomicType::NmToken)),
                "IDREFS" => Some(CastTarget::List(AtomicType::IdRef)),
                "ENTITIES" => Some(CastTarget::List(AtomicType::Entity)),
                _ => AtomicType::from_qname(name).filter(|t| *t != AtomicType::AnyAtomic).map(CastTarget::Atomic),
            };
            if let Some(target) = target {
                if args.len() != 1 {
                    return Err(Error::new(
                        "XPST0017",
                        format!("constructor function {name} takes exactly one argument"),
                    ));
                }
                let expr = boxed(self.compile(&args[0])?);
                return Ok(IrKind::Cast { expr, target, optional: true });
            }
            if AtomicType::is_known_unsupported(name) {
                return Err(Error::unsupported(format!("the type {name} is not supported yet")));
            }
        }
        let library = self.context.functions();
        match library.lookup(name, args.len()) {
            Some(function) => {
                let args = args.iter().map(|a| self.compile(a)).collect::<Result<_>>()?;
                Ok(IrKind::Call { function, args })
            }
            None if library.contains_name(name) => Err(Error::new(
                "XPST0017",
                format!("function {} is not defined with {} argument(s)", name.eqname(), args.len()),
            )),
            None if pegnix_functions::is_specified_function(name) => {
                Err(Error::unsupported(format!("the function {} is not implemented yet", name.eqname())))
            }
            None => Err(Error::new("XPST0017", format!("unknown function {}", name.eqname()))),
        }
    }
}

/// Rewrites `E/descendant-or-self::node()/child::T[P]` (the expansion of
/// `E//T[P]`) to `E/descendant::T[P]`. This is only equivalent when no
/// predicate can depend on the context position or size: with `[1]`,
/// positions are relative to each parent's children (`//book[1]` is not
/// `/descendant::book[1]`).
fn descendant_shortcut(lhs: Box<Ir>, rhs: Box<Ir>) -> IrKind {
    use pegnix_xdm::node::Axis;
    use pegnix_xdm::types::KindTest;

    let child_step = matches!(&rhs.kind, IrKind::Step { axis: Axis::Child, predicates, .. }
        if predicates.iter().all(is_position_independent_boolean));
    let inner_is_dos = matches!(&lhs.kind, IrKind::Path { rhs: inner, .. }
        if matches!(&inner.kind, IrKind::Step { axis: Axis::DescendantOrSelf, test: crate::ast::NodeTest::Kind(KindTest::AnyNode), predicates } if predicates.is_empty()));
    if !(child_step && inner_is_dos) {
        return IrKind::Path { lhs, rhs };
    }
    let (lhs_span, rhs_span) = (lhs.span, rhs.span);
    match (lhs.kind, rhs.kind) {
        (IrKind::Path { lhs: outer, .. }, IrKind::Step { test, predicates, .. }) => {
            let step = Ir::new(IrKind::Step { axis: Axis::Descendant, test, predicates }, rhs_span);
            IrKind::Path { lhs: outer, rhs: Box::new(step) }
        }
        (l, r) => IrKind::Path { lhs: Box::new(Ir::new(l, lhs_span)), rhs: Box::new(Ir::new(r, rhs_span)) },
    }
}

/// Whether a predicate always yields a boolean and never reads the context
/// position or size, so that filtering does not depend on position.
fn is_position_independent_boolean(predicate: &Ir) -> bool {
    let boolean_result = match &predicate.kind {
        IrKind::GeneralCompare(..)
        | IrKind::ValueCompare(..)
        | IrKind::NodeCompare(..)
        | IrKind::And(..)
        | IrKind::Or(..)
        | IrKind::InstanceOf { .. }
        | IrKind::Castable { .. } => true,
        IrKind::Call { function, .. } => {
            function.name().namespace() == Some(namespaces::FN)
                && matches!(
                    function.name().local_name(),
                    "not" | "boolean" | "exists" | "empty" | "contains" | "starts-with" | "ends-with"
                )
        }
        _ => false,
    };
    boolean_result && !reads_position(predicate)
}

/// Whether the expression calls a function that reads the focus position
/// or size (conservatively anywhere in the subtree).
fn reads_position(ir: &Ir) -> bool {
    let mut pending = vec![ir];
    while let Some(node) = pending.pop() {
        if let IrKind::Call { function, .. } = &node.kind {
            if function.name().namespace() == Some(namespaces::FN)
                && matches!(function.name().local_name(), "position" | "last")
            {
                return true;
            }
        }
        pending.extend(node.children());
    }
    false
}
