//! Static analysis: AST → IR.
//!
//! Resolves variables to slots, function calls to library entries and
//! constructor functions (`xs:integer(...)`) to casts, raises the required
//! static errors (`XPST0008`, `XPST0017`, ...), and folds constant
//! subexpressions.

mod explain;
mod fold;
mod functions;
pub(crate) mod infer;
pub(crate) mod ir;
pub(crate) mod types;

use pegnix_xdm::{AtomicType, AtomicValue, Error, QName, Result, Sequence, WorkBudget, namespaces};

use crate::ast::{BinaryOp, Expr, ExprKind};
use crate::static_context::StaticContext;
pub(crate) use explain::explain;

/// The constructor-function target for `xs:T` (shared with the evaluator).
pub(crate) fn constructor_target(name: &QName) -> Option<crate::ast::CastTarget> {
    Compiler::constructor_target(name)
}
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

pub(crate) fn compile(expr: &Expr, context: &StaticContext, budget: &WorkBudget) -> Result<Compiled> {
    let guard = pegnix_xdm::stack::StackGuard::new(context.max_stack_bytes());
    let frames = vec![Frame::default()];
    let mut compiler = Compiler { context, frames, externals: Vec::new(), depth: 0, guard, budget };
    let mut ir = compiler.compile(expr)?;
    let slots = compiler.frames.first().map_or(0, |f| f.next_slot);
    infer::annotate(&mut ir, slots, context.max_stack_bytes(), budget)?;
    Ok(Compiled { ir, externals: compiler.externals, slots })
}

/// The variables of one function body (the main expression is frame 0;
/// each inline function opens a new frame).
#[derive(Default)]
struct Frame {
    /// In-scope variables, innermost last, with their slots.
    scopes: Vec<(QName, usize)>,
    /// Outer variables used by this frame: name, how to read the value in
    /// the enclosing frame, and the slot it is copied into.
    captures: Vec<(QName, Ir, usize)>,
    next_slot: usize,
}

struct Compiler<'a> {
    context: &'a StaticContext,
    frames: Vec<Frame>,
    externals: Vec<QName>,
    depth: usize,
    guard: pegnix_xdm::stack::StackGuard,
    budget: &'a WorkBudget,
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
        self.budget.spend(1)?;
        let ir = self.compile_inner(expr).map_err(|e| e.with_span(expr.span));
        self.depth -= 1;
        fold::fold(ir?, self.context, self.budget)
    }

    fn frame(&mut self) -> &mut Frame {
        if self.frames.is_empty() {
            self.frames.push(Frame::default());
        }
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    /// Declares a variable in the current frame, returning its slot.
    fn declare(&mut self, var: &QName) -> usize {
        let frame = self.frame();
        let slot = frame.next_slot;
        frame.next_slot += 1;
        frame.scopes.push((var.clone(), slot));
        slot
    }

    fn bind<T>(&mut self, var: &QName, f: impl FnOnce(&mut Self, usize) -> Result<T>) -> Result<T> {
        let slot = self.declare(var);
        let result = f(self, slot);
        self.frame().scopes.pop();
        result
    }

    fn push_frame(&mut self) {
        self.frames.push(Frame::default());
    }

    fn pop_frame(&mut self) -> Frame {
        self.frames.pop().unwrap_or_default()
    }

    /// Resolves a local variable as seen from frame `index`, capturing it
    /// from enclosing frames as needed.
    fn resolve_local(&mut self, name: &QName, index: usize) -> Option<IrKind> {
        let frame = &self.frames[index];
        if let Some((_, slot)) = frame.scopes.iter().rev().find(|(v, _)| v == name) {
            return Some(IrKind::LocalVar { slot: *slot, name: name.clone() });
        }
        if let Some((_, _, slot)) = frame.captures.iter().find(|(v, _, _)| v == name) {
            return Some(IrKind::LocalVar { slot: *slot, name: name.clone() });
        }
        if index == 0 {
            return None;
        }
        let outer = self.resolve_local(name, index - 1)?;
        let frame = &mut self.frames[index];
        let slot = frame.next_slot;
        frame.next_slot += 1;
        frame.captures.push((name.clone(), Ir::new(outer, pegnix_xdm::Span::default()), slot));
        Some(IrKind::LocalVar { slot, name: name.clone() })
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
            ExprKind::NamedFunctionRef { .. }
            | ExprKind::PartialCall { .. }
            | ExprKind::DynamicCall { .. }
            | ExprKind::InlineFunction { .. }
            | ExprKind::MapConstructor(_)
            | ExprKind::SquareArray(_)
            | ExprKind::CurlyArray(_)
            | ExprKind::Lookup { .. } => self.function_expr(expr)?,
            _ => self.other(expr)?,
        };
        Ok(Ir::new(kind, expr.span))
    }

    fn other(&mut self, expr: &Expr) -> Result<IrKind> {
        Ok(match &expr.kind {
            ExprKind::Integer(i) => IrKind::Const(Box::new(Sequence::from(AtomicValue::integer(i.clone())))),
            ExprKind::Decimal(d) => IrKind::Const(Box::new(Sequence::from(AtomicValue::Decimal(d.clone())))),
            ExprKind::Double(d) => IrKind::Const(Box::new(Sequence::from(AtomicValue::Double(*d)))),
            ExprKind::String(s) => IrKind::Const(Box::new(Sequence::from(AtomicValue::string(s.clone())))),
            ExprKind::ContextItem => IrKind::ContextItem,
            ExprKind::Root => IrKind::Root,
            ExprKind::VarRef(name) => self.variable(name)?,
            ExprKind::Sequence(items) => {
                IrKind::Sequence(items.iter().map(|e| self.compile(e)).collect::<Result<_>>()?)
            }
            ExprKind::Step { axis, test, predicates } => IrKind::Step {
                axis: *axis,
                test: test.clone(),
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
            ExprKind::Path { .. } => IrKind::Path { lhs: a, rhs: b },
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
                IrKind::InstanceOf { expr: boxed(self.compile(expr)?), ty: ty.clone() }
            }
            ExprKind::TreatAs { expr, ty } => IrKind::TreatAs { expr: boxed(self.compile(expr)?), ty: ty.clone() },
            ExprKind::CastAs { expr, target, optional } => {
                IrKind::Cast { expr: boxed(self.compile(expr)?), target: target.clone(), optional: *optional }
            }
            ExprKind::CastableAs { expr, target, optional } => {
                IrKind::Castable { expr: boxed(self.compile(expr)?), target: target.clone(), optional: *optional }
            }
            _ => return Err(Error::new("XPST0003", "internal error: unexpected expression kind")),
        })
    }

    fn variable(&mut self, name: &QName) -> Result<IrKind> {
        if !self.frames.is_empty() {
            if let Some(kind) = self.resolve_local(name, self.frames.len() - 1) {
                return Ok(kind);
            }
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
        Err(Error::new("XPST0008", format!("variable ${} is not declared", name.readable())))
    }

    fn function_call(&mut self, name: &QName, args: &[Expr]) -> Result<IrKind> {
        // Constructor functions for atomic types (§3.18.1.1 of XPath 3.1,
        // F&O §18): xs:T($arg) is equivalent to `$arg cast as xs:T?`.
        let target = self.any_constructor_target(name);
        if target.is_some() || name.namespace() == Some(namespaces::XS) {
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
                format!("function {} is not defined with {} argument(s)", name.readable(), args.len()),
            )),
            None if pegnix_functions::is_specified_function(name) => {
                Err(Error::unsupported(format!("the function {} is not implemented yet", name.eqname())))
            }
            None => Err(Error::new("XPST0017", format!("unknown function {}", name.readable()))),
        }
    }
}
