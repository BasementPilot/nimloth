//! Which functions an expression uses, as it was written.

use nimloth_functions::EvaluationLimits;
use nimloth_xdm::stack::StackGuard;
use nimloth_xdm::{AtomicValue, Error, QName, Result, Span};

use crate::ast::{Expr, ExprKind, KeySpecifier};

/// A place where an expression names a function.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct FunctionUse {
    /// The expanded name of the function, also of constructors such as `xs:date`.
    pub name: QName,
    /// How many arguments the function has.
    pub arity: usize,
    /// How the function is used.
    pub kind: FunctionUseKind,
    /// The arguments: the value of a literal, which can have a sign, and `None`
    /// for everything else. Empty for a [reference](FunctionUseKind::Reference).
    pub arguments: Vec<Option<AtomicValue>>,
    /// The place in the source.
    pub span: Span,
}

/// How an expression uses a function.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FunctionUseKind {
    /// It is called, as in `f(1)` and `1 => f()`.
    Call,
    /// Some arguments are still open, as in `f(1, ?)`.
    Partial,
    /// It is a value, as in `f#1`.
    Reference,
}

/// The functions that `expr` names, in the order of the source.
///
/// # Errors
///
/// Expressions of XQuery are not supported.
pub(crate) fn function_uses(expr: &Expr) -> Result<Vec<FunctionUse>> {
    let guard = StackGuard::new(EvaluationLimits::default().max_stack_bytes);
    let mut search = Search { found: Vec::new(), guard };
    search.visit(expr)?;
    search.found.sort_by_key(|found| (found.span.start, std::cmp::Reverse(found.span.end)));
    Ok(search.found)
}

struct Search {
    found: Vec<FunctionUse>,
    guard: StackGuard,
}

impl Search {
    fn add(&mut self, name: &QName, kind: FunctionUseKind, arguments: Vec<Option<AtomicValue>>, span: Span) {
        self.found.push(FunctionUse { name: name.clone(), arity: arguments.len(), kind, arguments, span });
    }

    fn all<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) -> Result<()> {
        exprs.into_iter().try_for_each(|expr| self.visit(expr))
    }

    fn visit(&mut self, expr: &Expr) -> Result<()> {
        if self.guard.exhausted() {
            return Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, "the expression is nested too deeply"));
        }
        match &expr.kind {
            ExprKind::FunctionCall { name, args, .. } => {
                self.add(name, FunctionUseKind::Call, args.iter().map(literal).collect(), expr.span);
                self.all(args)
            }
            ExprKind::PartialCall { name, args, .. } => {
                let arguments = args.iter().map(|arg| arg.as_ref().and_then(literal)).collect();
                self.add(name, FunctionUseKind::Partial, arguments, expr.span);
                self.all(args.iter().flatten())
            }
            ExprKind::NamedFunctionRef { name, arity } => {
                // The arity is a number in the source, and can be a large one.
                let found = FunctionUse {
                    name: QName::clone(name),
                    arity: *arity,
                    kind: FunctionUseKind::Reference,
                    arguments: Vec::new(),
                    span: expr.span,
                };
                self.found.push(found);
                Ok(())
            }
            ExprKind::InlineFunction { body, .. } | ExprKind::CurlyArray(body) => self.visit(body),
            ExprKind::DynamicCall { function, args } => {
                self.visit(function)?;
                self.all(args.iter().flatten())
            }
            ExprKind::MapConstructor(entries) => self.all(entries.iter().flat_map(|(key, value)| [key, value])),
            ExprKind::SquareArray(exprs) | ExprKind::Sequence(exprs) => self.all(exprs),
            ExprKind::Step { predicates, .. } => self.all(predicates),
            ExprKind::Lookup { base, key } => {
                self.all(base.as_deref())?;
                if let KeySpecifier::Expr(key) = key { self.visit(key) } else { Ok(()) }
            }
            ExprKind::Filter { base: a, predicate: b }
            | ExprKind::Path { lhs: a, rhs: b }
            | ExprKind::SimpleMap { lhs: a, rhs: b }
            | ExprKind::Binary { lhs: a, rhs: b, .. }
            | ExprKind::For { input: a, body: b, .. }
            | ExprKind::Let { value: a, body: b, .. }
            | ExprKind::Quantified { input: a, body: b, .. } => {
                self.visit(a)?;
                self.visit(b)
            }
            ExprKind::Calculation { first, rest } => {
                self.visit(first)?;
                self.all(rest.iter().map(|(_, operand)| operand))
            }
            ExprKind::If { condition, then_branch, else_branch } => {
                self.visit(condition)?;
                self.visit(then_branch)?;
                self.visit(else_branch)
            }
            ExprKind::Unary { operand: expr, .. }
            | ExprKind::InstanceOf { expr, .. }
            | ExprKind::TreatAs { expr, .. }
            | ExprKind::CastAs { expr, .. }
            | ExprKind::CastableAs { expr, .. } => self.visit(expr),
            ExprKind::Integer(_)
            | ExprKind::Decimal(_)
            | ExprKind::Double(_)
            | ExprKind::String(_)
            | ExprKind::VarRef(_)
            | ExprKind::ContextItem
            | ExprKind::Root => Ok(()),
            ExprKind::Query(_) => Err(Error::unsupported("the functions that an expression of XQuery uses")),
        }
    }
}

/// The value of a literal, also with signs.
fn literal(expr: &Expr) -> Option<AtomicValue> {
    let (mut expr, mut negative, mut signed) = (expr, false, false);
    while let ExprKind::Unary { negate, operand } = &expr.kind {
        (expr, negative, signed) = (operand, negative != *negate, true);
    }
    let value = match &expr.kind {
        ExprKind::Integer(number) => AtomicValue::integer(number.clone()),
        ExprKind::Decimal(number) => AtomicValue::Decimal(number.clone()),
        ExprKind::Double(number) => AtomicValue::Double(*number),
        ExprKind::String(text) if !signed => AtomicValue::string(text.clone()),
        _ => return None,
    };
    if negative { nimloth_xdm::atomic::negate(&value).ok() } else { Some(value) }
}
