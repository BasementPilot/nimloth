//! Compilation of function items, maps, arrays and lookups (milestone 5).

use std::sync::Arc;

use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{AtomicType, Error, Item, QName, Result, Sequence, namespaces};

use super::Compiler;
use super::ir::{InlineFunctionDef, Ir, IrKind, LookupKey};
use crate::ast::{CastTarget, Expr, ExprKind, KeySpecifier, Param};
use crate::eval::function::{BuiltinFunction, ConstructorFunction, Origin};

impl Compiler<'_> {
    /// Dispatches the function, map, array and lookup expressions.
    #[inline(never)]
    pub(super) fn function_expr(&mut self, expr: &Expr) -> Result<IrKind> {
        match &expr.kind {
            ExprKind::NamedFunctionRef { name, arity } => self.named_function_ref(name, *arity),
            ExprKind::PartialCall { name, args, at } => {
                self.partial_call(name, args, expr.span).map_err(|e| e.with_span(*at))
            }
            ExprKind::DynamicCall { function, args } => self.dynamic_call(function, args),
            ExprKind::InlineFunction { params, result, body } => self.inline_function(params, result.as_deref(), body),
            ExprKind::MapConstructor(entries) => self.map_constructor(entries),
            ExprKind::SquareArray(members) => self.array_constructor(true, members),
            ExprKind::CurlyArray(body) => self.array_constructor(false, std::slice::from_ref(&**body)),
            ExprKind::Lookup { base, key } => self.lookup(base.as_deref(), key),
            _ => Err(Error::new("XPST0003", "internal error: unexpected expression kind")),
        }
    }

    /// The constructor-function target for `xs:T`, if `name` is one.
    pub(super) fn constructor_target(name: &QName) -> Option<CastTarget> {
        if name.namespace() != Some(namespaces::XS) {
            return None;
        }
        match name.local_name() {
            "numeric" => Some(CastTarget::Numeric),
            "error" => Some(CastTarget::Error),
            "NMTOKENS" => Some(CastTarget::List(AtomicType::NmToken)),
            "IDREFS" => Some(CastTarget::List(AtomicType::IdRef)),
            "ENTITIES" => Some(CastTarget::List(AtomicType::Entity)),
            _ => AtomicType::from_qname(name).filter(|t| *t != AtomicType::AnyAtomic).map(CastTarget::Atomic),
        }
    }

    /// The target of the constructor function `name`, for built-in types
    /// and for user-defined simple types in scope (F&O 3.1 §18.2).
    pub(super) fn any_constructor_target(&self, name: &QName) -> Option<CastTarget> {
        if name.namespace() == Some(namespaces::XS) {
            return Self::constructor_target(name);
        }
        let ty = self.context.schema()?.type_definition(name).filter(|t| t.is_simple())?;
        (!self.context.functions().contains_name(name)).then_some(CastTarget::Schema(ty))
    }

    /// `name#arity` (XPath 3.1 §3.1.6).
    pub(super) fn named_function_ref(&mut self, name: &QName, arity: usize) -> Result<IrKind> {
        self.function_ref(name, arity, false)
    }

    /// The same for the function of a static call with placeholders (`is_partial`).
    fn function_ref(&mut self, name: &QName, arity: usize, is_partial: bool) -> Result<IrKind> {
        if let Some(target) = self.any_constructor_target(name) {
            if arity != 1 {
                return Err(Error::new("XPST0017", format!("constructor function {name} has arity 1, not {arity}")));
            }
            let item = ConstructorFunction { name: name.clone(), target, stat: Arc::clone(&self.stat) };
            return Ok(IrKind::Const(Box::new(Sequence::one(Item::Function(Arc::new(item))))));
        }
        let library = self.context.functions().clone();
        match library.lookup(name, arity).map(|f| if is_partial { f } else { f.referred() }) {
            // References to functions that read the focus, the clock or the
            // implicit timezone are created at run time (so they are never
            // constant-folded and capture the focus of their evaluation).
            Some(function)
                if function.is_focus_dependent()
                    || function.is_context_dependent()
                    || name.is(Some(namespaces::FN), "static-base-uri") =>
            {
                Ok(IrKind::FocusFunctionRef { function, arity })
            }
            Some(function) => {
                // Default collation, base URI and the like are those of the reference.
                let origin = Some(Origin { stat: Arc::clone(&self.stat), initial: None });
                let item = BuiltinFunction { function, arity, focus: None, origin };
                Ok(IrKind::Const(Box::new(Sequence::one(Item::Function(Arc::new(item))))))
            }
            None if library.is_missing(name) => {
                Err(Error::unsupported(format!("the function {} is not implemented yet", name.eqname())))
            }
            None if AtomicType::is_known_unsupported(name) => {
                Err(Error::unsupported(format!("the type {name} is not supported yet")))
            }
            None => Err(Error::new("XPST0017", format!("no function {}#{arity} is available", name.eqname()))),
        }
    }

    /// A static call with placeholders: a dynamic call of the named
    /// function reference (§3.1.5.1, partial function application).
    pub(super) fn partial_call(
        &mut self,
        name: &QName,
        args: &[Option<Expr>],
        span: nimloth_xdm::Span,
    ) -> Result<IrKind> {
        let reference = self.function_ref(name, args.len(), true)?;
        let function = Box::new(Ir::new(reference, span));
        let args = args.iter().map(|a| a.as_ref().map(|e| self.compile(e)).transpose()).collect::<Result<_>>()?;
        Ok(IrKind::DynamicCall { function, args })
    }

    pub(super) fn dynamic_call(&mut self, function: &Expr, args: &[Option<Expr>]) -> Result<IrKind> {
        let function = Box::new(self.compile(function)?);
        let args = args.iter().map(|a| a.as_ref().map(|e| self.compile(e)).transpose()).collect::<Result<_>>()?;
        Ok(IrKind::DynamicCall { function, args })
    }

    /// An inline function: compiled in a new variable frame; outer
    /// variables it uses become captures.
    pub(super) fn inline_function(
        &mut self,
        params: &[Param],
        result: Option<&SequenceType>,
        body: &Expr,
    ) -> Result<IrKind> {
        self.push_frame();
        for param in params {
            self.declare(&param.name);
        }
        let span = body.span;
        let body = self.compile(body);
        let frame = self.pop_frame();
        let body = body?;
        let any = SequenceType::any();
        let def = InlineFunctionDef {
            params: params.iter().map(|p| p.ty.clone().unwrap_or_else(|| any.clone())).collect(),
            result: result.cloned().unwrap_or(any),
            body,
            slots: frame.next_slot,
            text: Arc::clone(&self.text),
        };
        // The body is where the variables are needed: errors name that place.
        let captures = frame.captures.into_iter().map(|(_, outer, slot)| (Ir { span, ..outer }, slot)).collect();
        Ok(IrKind::InlineFunction { def: Arc::new(def), captures })
    }

    pub(super) fn map_constructor(&mut self, entries: &[(Expr, Expr)]) -> Result<IrKind> {
        let entries = entries.iter().map(|(k, v)| Ok((self.compile(k)?, self.compile(v)?))).collect::<Result<_>>()?;
        Ok(IrKind::MapConstructor(entries))
    }

    pub(super) fn array_constructor(&mut self, square: bool, members: &[Expr]) -> Result<IrKind> {
        let members = members.iter().map(|m| self.compile(m)).collect::<Result<_>>()?;
        Ok(IrKind::ArrayConstructor { square, members })
    }

    pub(super) fn lookup(&mut self, base: Option<&Expr>, key: &KeySpecifier) -> Result<IrKind> {
        let base = base.map(|b| self.compile(b).map(Box::new)).transpose()?;
        let key = match key {
            KeySpecifier::Name(n) => LookupKey::Name(n.clone()),
            KeySpecifier::Integer(i) => LookupKey::Integer(i.clone()),
            KeySpecifier::Expr(e) => LookupKey::Expr(Box::new(self.compile(e)?)),
            KeySpecifier::Wildcard => LookupKey::Wildcard,
        };
        Ok(IrKind::Lookup { base, key })
    }
}
