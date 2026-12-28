//! Function items and dynamic function calls (XPath 3.1 §3.1.5).

use std::any::Any;
use std::sync::Arc;

use nimloth_functions::{CoercedFunction, FunctionDefinition};
use nimloth_xdm::schema::Variety;
use nimloth_xdm::types::{ItemType, Occurrence, SequenceType};
use nimloth_xdm::{AtomicType, AtomicValue, Error, FunctionItem, Item, QName, Result, SchemaType, Sequence};

use super::joint::{Branch, Joining};
use super::{Evaluator, Focus, StaticPart};
use crate::ast::CastTarget;
use crate::compile::ir::{InlineFunctionDef, Ir, IrKind, LookupKey};

/// A reference to a built-in function (`fn:abs#1`). Focus-dependent
/// functions carry the focus that was current when the reference was
/// created.
#[derive(Debug)]
pub(crate) struct BuiltinFunction {
    pub function: Arc<FunctionDefinition>,
    pub arity: usize,
    pub focus: Option<Focus>,
    /// The static context and the initial context item of the reference, if
    /// the function reads them.
    pub origin: Option<Origin>,
}

/// Where a function item was created.
#[derive(Clone, Debug)]
pub(crate) struct Origin {
    pub stat: Arc<StaticPart>,
    pub initial: Option<Item>,
}

impl FunctionItem for BuiltinFunction {
    fn name(&self) -> Option<QName> {
        Some(self.function.name().clone())
    }
    fn arity(&self) -> usize {
        self.arity
    }
    fn parameter_types(&self) -> Vec<SequenceType> {
        let signature = self.function.signature();
        (0..self.arity).map(|i| signature.param_type(i).cloned().unwrap_or_else(SequenceType::any)).collect()
    }
    fn return_type(&self) -> SequenceType {
        self.function.signature().return_type.clone()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A constructor function such as `xs:integer#1`.
#[derive(Debug)]
pub(crate) struct ConstructorFunction {
    pub name: QName,
    pub target: CastTarget,
    /// The static context of the reference, for the prefixes of names.
    pub stat: Arc<StaticPart>,
}

impl FunctionItem for ConstructorFunction {
    fn name(&self) -> Option<QName> {
        Some(self.name.clone())
    }
    fn arity(&self) -> usize {
        1
    }
    fn parameter_types(&self) -> Vec<SequenceType> {
        vec![SequenceType::atomic(AtomicType::AnyAtomic, Occurrence::Optional)]
    }
    fn return_type(&self) -> SequenceType {
        match self.target {
            CastTarget::Schema(ref t) => schema_result(t),
            CastTarget::Atomic(t) => SequenceType::atomic(t, Occurrence::Optional),
            CastTarget::Numeric => SequenceType::new(ItemType::Numeric, Occurrence::Optional),
            CastTarget::Error => SequenceType::EMPTY,
            CastTarget::List(t) => SequenceType::atomic(t, Occurrence::ZeroOrMore),
        }
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The result type of a constructor function for a user-defined type.
fn schema_result(t: &Arc<SchemaType>) -> SequenceType {
    if t.is_generalized_atomic() {
        return SequenceType::new(ItemType::Schema(Arc::clone(t)), Occurrence::Optional);
    }
    match &t.variety {
        // With facets it is no type for values, but the one that it restricts
        // is.
        Variety::Union(_) if t.restricted_union => match &t.base {
            Some(base) => schema_result(base),
            None => SequenceType::atomic(AtomicType::AnyAtomic, Occurrence::ZeroOrMore),
        },
        Variety::List(item) if item.is_generalized_atomic() => {
            SequenceType::new(ItemType::Schema(Arc::clone(item)), Occurrence::ZeroOrMore)
        }
        _ => SequenceType::atomic(AtomicType::AnyAtomic, Occurrence::ZeroOrMore),
    }
}

/// A closure created by an inline function expression: the compiled
/// function and the values of the variables it captured.
#[derive(Debug)]
pub(crate) struct Closure {
    pub def: Arc<InlineFunctionDef>,
    /// The static context of the expression it is part of.
    pub stat: Arc<StaticPart>,
    pub captured: Vec<(usize, Sequence)>,
}

impl FunctionItem for Closure {
    fn held_items(&self) -> Vec<&Item> {
        self.captured.iter().flat_map(|(_, value)| value.iter()).collect()
    }
    fn detach_items(&mut self) -> Vec<Item> {
        self.captured.drain(..).flat_map(|(_, mut s)| s.take_items()).collect()
    }
    fn name(&self) -> Option<QName> {
        None
    }
    fn arity(&self) -> usize {
        self.def.params.len()
    }
    fn parameter_types(&self) -> Vec<SequenceType> {
        self.def.params.clone()
    }
    fn return_type(&self) -> SequenceType {
        self.def.result.clone()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The result of partial function application: `base` with some
/// arguments fixed (`None` marks the remaining parameters, in order).
#[derive(Debug)]
pub(crate) struct PartialFunction {
    pub base: Item,
    pub bound: Vec<Option<Sequence>>,
    /// The signature. It is not looked up in `base`, as those can be nested to any depth.
    params: Vec<SequenceType>,
    result: SequenceType,
}

impl PartialFunction {
    fn new(base: Item, bound: Vec<Option<Sequence>>) -> Self {
        let all = parameter_types(&base).into_iter().map(Some).chain(std::iter::repeat(None));
        let open = bound.iter().zip(all).filter(|(b, _)| b.is_none());
        let params = open.map(|(_, ty)| ty.unwrap_or_else(SequenceType::any)).collect();
        let result = return_type(&base);
        Self { base, bound, params, result }
    }

    /// All arguments for `base`.
    #[inline(never)]
    fn complete(&self, args: Vec<Sequence>) -> Vec<Sequence> {
        let mut supplied = args.into_iter();
        self.bound.iter().map(|b| b.clone().or_else(|| supplied.next()).unwrap_or_default()).collect()
    }
}

impl FunctionItem for PartialFunction {
    fn held_items(&self) -> Vec<&Item> {
        std::iter::once(&self.base).chain(self.bound.iter().flatten().flat_map(|value| value.iter())).collect()
    }
    fn detach_items(&mut self) -> Vec<Item> {
        let mut out = vec![std::mem::replace(&mut self.base, Item::Atomic(AtomicValue::Boolean(false)))];
        for mut bound in self.bound.drain(..).flatten() {
            out.extend(bound.take_items());
        }
        out
    }
    fn name(&self) -> Option<QName> {
        None
    }
    fn arity(&self) -> usize {
        self.params.len()
    }
    fn parameter_types(&self) -> Vec<SequenceType> {
        self.params.clone()
    }
    fn return_type(&self) -> SequenceType {
        self.result.clone()
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

// Nested closures and partial applications are torn down iteratively, so
// that deeply nested values cannot overflow the stack when dropped.
impl Drop for Closure {
    fn drop(&mut self) {
        nimloth_xdm::drop_items(self.detach_items());
    }
}

impl Drop for PartialFunction {
    fn drop(&mut self) {
        nimloth_xdm::drop_items(self.detach_items());
    }
}

/// The arity of a function item (maps and arrays have arity 1).
pub(crate) fn arity(item: &Item) -> Option<usize> {
    match item {
        Item::Function(f) => Some(f.arity()),
        Item::Map(_) | Item::Array(_) => Some(1),
        _ => None,
    }
}

fn parameter_types(item: &Item) -> Vec<SequenceType> {
    match item {
        Item::Function(f) => f.parameter_types(),
        Item::Map(_) => vec![SequenceType::atomic(AtomicType::AnyAtomic, Occurrence::One)],
        Item::Array(_) => vec![SequenceType::atomic(AtomicType::Integer, Occurrence::One)],
        _ => Vec::new(),
    }
}

/// The target of a dynamic call.
#[inline(never)]
fn called(value: &Sequence) -> Result<Item> {
    match value.as_slice() {
        [item] if item.is_function() => Ok(item.clone()),
        _ => Err(Error::new(
            "XPTY0004",
            format!("the target of a dynamic call must be a single function, got {} item(s)", value.len()),
        )),
    }
}

fn return_type(item: &Item) -> SequenceType {
    match item {
        Item::Function(f) => f.return_type(),
        _ => SequenceType::any(),
    }
}

impl Evaluator<'_> {
    /// Calls a function item with argument values (dynamic function call,
    /// §3.1.5.1): checks the arity and dispatches on the kind of function.
    pub(crate) fn call_item(&mut self, function: &Item, args: Vec<Sequence>) -> Result<Sequence> {
        // Calls through function items can nest without passing through
        // `eval` (partial applications of partial applications), so they
        // are bounded by the same depth and stack limits.
        self.depth += 1;
        let result = if self.depth > self.env.limits.max_depth || self.guard.exhausted() {
            Err(Error::dynamic_limit_of(nimloth_xdm::LimitKind::Depth, "function calls are nested too deeply"))
        } else {
            self.env.budget.spend(1).and_then(|()| self.call_item_inner(function, args))
        };
        self.depth -= 1;
        result
    }

    fn call_item_inner(&mut self, function: &Item, args: Vec<Sequence>) -> Result<Sequence> {
        let Some(expected) = arity(function) else {
            return Err(Error::new("XPTY0004", format!("{} is not a function", function.describe())));
        };
        if expected != args.len() {
            return Err(Error::new(
                "XPTY0004",
                format!("{} called with {} argument(s)", function.describe(), args.len()),
            ));
        }
        match function {
            Item::Map(map) => {
                let key = self.single_key(&args[0])?;
                Ok(map.get(&key).cloned().unwrap_or_default())
            }
            Item::Array(array) => {
                let position = self.array_index(&args[0])?;
                array_member(array, &position).cloned()
            }
            Item::Function(f) => {
                let Some(host) = self.env.host else { return self.call_function_item(f.as_ref(), args) };
                let state = host.begin_call();
                let result = self.call_function_item(f.as_ref(), args);
                host.end_call(state);
                result
            }
            _ => Err(Error::new("XPTY0004", "not a function")),
        }
    }

    /// Every kind of function has a method of its own, so that this frame
    /// stays small.
    fn call_function_item(&mut self, f: &dyn FunctionItem, args: Vec<Sequence>) -> Result<Sequence> {
        let any = f.as_any();
        if let Some(closure) = any.downcast_ref::<Closure>() {
            return self.call_closure(closure, args);
        }
        if let Some(builtin) = any.downcast_ref::<BuiltinFunction>() {
            return self.call_builtin(builtin, args);
        }
        if let Some(partial) = any.downcast_ref::<PartialFunction>() {
            return self.call_item(&partial.base, partial.complete(args));
        }
        if let Some(closure) = any.downcast_ref::<nimloth_functions::HostClosure>() {
            let mut context = super::call::CallContext { eval: self, focus: None };
            return closure.call(&mut context, args);
        }
        if let Some(coerced) = any.downcast_ref::<CoercedFunction>() {
            let converted = self.converted(args, &coerced.test.params)?;
            let result = self.call_item(&coerced.inner, converted)?;
            return self.convert(result, &coerced.test.result);
        }
        if let Some(native) = any.downcast_ref::<nimloth_functions::NativeClosure>() {
            return self.call_native(native, args);
        }
        if let Some(constructor) = any.downcast_ref::<ConstructorFunction>() {
            return self.call_constructor(constructor, args);
        }
        Err(Error::unsupported(format!("cannot call {f:?}")))
    }

    #[inline(never)]
    fn converted(&self, args: Vec<Sequence>, types: &[SequenceType]) -> Result<Vec<Sequence>> {
        args.into_iter().zip(types).map(|(a, t)| self.convert(a, t)).collect()
    }

    #[inline(never)]
    fn call_builtin(&mut self, builtin: &BuiltinFunction, args: Vec<Sequence>) -> Result<Sequence> {
        let values = self.convert_arguments(&builtin.function, args, &[])?;
        let (stat, mut initial) = match builtin.origin.clone() {
            Some(origin) => (origin.stat, origin.initial),
            None => (Arc::clone(&self.stat), self.initial.clone()),
        };
        // The item for a function like `current` of the host language
        // is not a part of the closure.
        if builtin.function.is_of_host() {
            initial = None;
        }
        let stat = std::mem::replace(&mut self.stat, stat);
        let initial = std::mem::replace(&mut self.initial, initial);
        let result = self.invoke_builtin(&builtin.function, &values, builtin.focus.as_ref());
        self.stat = stat;
        self.initial = initial;
        result
    }

    #[inline(never)]
    fn call_native(&mut self, native: &nimloth_functions::NativeClosure, args: Vec<Sequence>) -> Result<Sequence> {
        let mut values = native.captured.clone();
        values.extend(self.converted(args, &native.params)?);
        let mut context = super::call::CallContext { eval: self, focus: None };
        let result = (native.function)(&mut context, &values)?;
        self.convert(result, &native.result)
    }

    #[inline(never)]
    fn call_constructor(&mut self, constructor: &ConstructorFunction, args: Vec<Sequence>) -> Result<Sequence> {
        let value = self.convert(args.into_iter().next().unwrap_or_default(), &constructor.parameter_types()[0])?;
        let stat = std::mem::replace(&mut self.stat, Arc::clone(&constructor.stat));
        let result = self.cast(value, &constructor.target, true);
        self.stat = stat;
        result
    }

    fn origin(&self) -> Origin {
        Origin { stat: Arc::clone(&self.stat), initial: self.initial.clone() }
    }

    /// The variables of a closure when it is called.
    #[inline(never)]
    fn closure_frame(&self, closure: &Closure, args: Vec<Sequence>) -> Result<Vec<Sequence>> {
        let def = &closure.def;
        let mut frame = vec![Sequence::empty(); def.slots.max(args.len())];
        for (i, (value, ty)) in args.into_iter().zip(&def.params).enumerate() {
            frame[i] = self.convert(value, ty)?;
        }
        for (slot, value) in &closure.captured {
            if let Some(cell) = frame.get_mut(*slot) {
                *cell = value.clone();
            }
        }
        Ok(frame)
    }

    /// Runs a closure in a fresh variable frame with an absent focus.
    #[inline(never)]
    fn call_closure(&mut self, closure: &Closure, args: Vec<Sequence>) -> Result<Sequence> {
        let def = &closure.def;
        let frame = self.closure_frame(closure, args)?;
        let saved = std::mem::replace(&mut self.locals, frame);
        let stat = std::mem::replace(&mut self.stat, Arc::clone(&closure.stat));
        let initial = self.initial.take();
        let result = self.eval(&def.body, None);
        self.locals = saved;
        self.stat = stat;
        self.initial = initial;
        let result = result.map_err(|e| match &closure.stat.module {
            Some(_) => closure.stat.locate(e),
            None if Arc::ptr_eq(&self.stat, &closure.stat) => def.text.locate(e),
            None => def.text.locate(e).elsewhere(),
        })?;
        self.convert(result, &def.result)
    }

    /// A function of the static context as an item, if there is one.
    pub(crate) fn named_function(stat: &Arc<StaticPart>, name: &QName, arity: usize) -> Option<Item> {
        let function = stat.functions.lookup(name, arity)?;
        let origin = Some(Origin { stat: Arc::clone(stat), initial: None });
        Some(Item::Function(Arc::new(BuiltinFunction { function, arity, focus: None, origin })))
    }

    /// `fn:function-lookup` (F&O §16.2.1): constructor functions and
    /// library functions; focus-dependent ones capture `focus`. Functions
    /// defined by the specification but not implemented yet raise
    /// `nmlt:NMLT0002` instead of pretending not to exist.
    pub(crate) fn lookup_function(&self, name: &QName, arity: usize, focus: Option<&Focus>) -> Result<Option<Item>> {
        let user_type = || {
            let t = self.stat.schema.as_ref()?.type_definition(name).filter(|t| t.is_simple())?;
            (!self.stat.functions.contains_name(name)).then_some(CastTarget::Schema(t))
        };
        if let Some(target) = crate::compile::constructor_target(name).or_else(user_type) {
            return Ok((arity == 1).then(|| {
                let stat = Arc::clone(&self.stat);
                Item::Function(Arc::new(ConstructorFunction { name: name.clone(), target, stat }))
            }));
        }
        let Some(function) = self.stat.functions.lookup(name, arity) else {
            if self.stat.functions.is_missing(name) {
                return Err(Error::unsupported(format!("the function {} is not implemented yet", name.eqname())));
            }
            return Ok(None);
        };
        let Some(function) = function.found() else { return Ok(None) };
        let focus = if function.is_focus_dependent() { focus.cloned() } else { None };
        Ok(Some(Item::Function(Arc::new(BuiltinFunction { function, arity, focus, origin: Some(self.origin()) }))))
    }
}

/// The member at a 1-based position, or `FOAY0001`.
pub(crate) fn array_member<'a>(
    array: &'a nimloth_xdm::XdmArray,
    position: &nimloth_xdm::Integer,
) -> Result<&'a Sequence> {
    position.to_usize().and_then(|p| array.get(p)).ok_or_else(|| {
        Error::new("FOAY0001", format!("array index {position} is out of bounds (size {})", array.len()))
    })
}

impl Evaluator<'_> {
    /// A map key: exactly one atomic value after atomization.
    pub(super) fn single_key(&self, arg: &Sequence) -> Result<AtomicValue> {
        let mut atoms = self.atomize(arg)?;
        let count = atoms.len();
        let wrong = || Error::new("XPTY0004", format!("a map key must be a single atomic value, got {count} items"));
        if count == 1 { atoms.pop().ok_or_else(wrong) } else { Err(wrong()) }
    }

    /// An array position: a single integer.
    fn array_index(&self, arg: &Sequence) -> Result<nimloth_xdm::Integer> {
        let converted = self.convert(arg.clone(), &SequenceType::atomic(AtomicType::Integer, Occurrence::One))?;
        match converted.first().and_then(Item::as_atomic) {
            Some(a) if a.atomic_type().is_integer() => match a.plain() {
                AtomicValue::Integer(i, _) => Ok(i.clone()),
                _ => Err(Error::new("XPTY0004", "an array index must be an xs:integer")),
            },
            _ => Err(Error::new("XPTY0004", "an array index must be an xs:integer")),
        }
    }

    /// Evaluates a function-related IR node.
    pub(super) fn eval_function_kind(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        match &ir.kind {
            IrKind::FocusFunctionRef { function, arity } => Ok(self.function_reference(function, *arity, focus)),
            IrKind::InlineFunction { def, captures } => self.inline_function(def, captures, focus),
            IrKind::DynamicCall { function, args } => self.dynamic_call(function, args, focus),
            IrKind::MapConstructor(entries) => self.map_constructor(entries, focus),
            IrKind::ArrayConstructor { square, members } => self.array_constructor(*square, members, focus),
            IrKind::Lookup { base, key } => self.lookup_expression(base.as_deref(), key, focus),
            _ => Err(Error::new("XPST0003", "internal error: not a function expression")),
        }
    }

    #[inline(never)]
    fn function_reference(&self, function: &Arc<FunctionDefinition>, arity: usize, focus: Option<&Focus>) -> Sequence {
        let item =
            BuiltinFunction { function: function.clone(), arity, focus: focus.cloned(), origin: Some(self.origin()) };
        Sequence::one(Item::Function(Arc::new(item)))
    }

    #[inline(never)]
    fn inline_function(
        &mut self,
        def: &Arc<InlineFunctionDef>,
        captures: &[(Ir, usize)],
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        let mut captured = Vec::with_capacity(captures.len());
        for (expr, slot) in captures {
            captured.push((*slot, self.eval(expr, focus)?));
        }
        Ok(Sequence::one(Item::Function(Arc::new(Closure {
            def: def.clone(),
            stat: Arc::clone(&self.stat),
            captured,
        }))))
    }

    #[inline(never)]
    fn dynamic_call(&mut self, function: &Ir, args: &[Option<Ir>], focus: Option<&Focus>) -> Result<Sequence> {
        let f = self.eval(function, focus)?;
        let f = called(&f)?;
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            values.push(match arg {
                Some(a) => Some(self.eval(a, focus)?),
                None => None,
            });
        }
        if values.iter().any(Option::is_none) {
            return self.partially_applied(f, values);
        }
        self.call_item(&f, values.into_iter().flatten().collect())
    }

    /// The arguments that are there are converted now (§3.1.5.1), which also saves doing it for every call.
    #[inline(never)]
    fn partially_applied(&self, base: Item, mut bound: Vec<Option<Sequence>>) -> Result<Sequence> {
        if arity(&base) != Some(bound.len()) {
            return Err(Error::new(
                "XPTY0004",
                format!("{} cannot be partially applied to {} arguments", base.describe(), bound.len()),
            ));
        }
        let builtin = match &base {
            Item::Function(f) => f.as_any().downcast_ref::<BuiltinFunction>(),
            _ => None,
        };
        let given = bound.iter_mut().enumerate().filter_map(|(i, value)| Some((i, value.as_mut()?)));
        match builtin {
            Some(builtin) => self.convert_each(&builtin.function, given, |_| None)?,
            None => {
                let types = parameter_types(&base);
                for (i, value) in given {
                    if let Some(ty) = types.get(i) {
                        *value = self.convert(std::mem::take(value), ty)?;
                    }
                }
            }
        }
        Ok(Sequence::one(Item::Function(Arc::new(PartialFunction::new(base, bound)))))
    }

    #[inline(never)]
    fn map_constructor(&mut self, entries: &[(Ir, Ir)], focus: Option<&Focus>) -> Result<Sequence> {
        let mut map = nimloth_xdm::XdmMap::new();
        if entries.len() > 1 && self.may_read() {
            for ((k, _), (key, value)) in entries.iter().zip(self.joined_entries(entries, focus)?) {
                if !map.insert_new(key.clone(), value) {
                    return Err(duplicate_key(&key).with_span(k.span));
                }
            }
            return Ok(Sequence::one(Item::Map(map)));
        }
        for (k, v) in entries {
            let key = self.entry_key(k, focus)?;
            let value = self.eval(v, focus)?;
            if !map.insert_new(key.clone(), value) {
                return Err(duplicate_key(&key).with_span(k.span));
            }
        }
        Ok(Sequence::one(Item::Map(map)))
    }

    pub(super) fn entry_key(&mut self, key: &Ir, focus: Option<&Focus>) -> Result<AtomicValue> {
        let key = self.eval(key, focus)?;
        self.single_key(&key)
    }

    /// The entries of a map that may all need the same content of a streamed
    /// document.
    #[inline(never)]
    fn joined_entries(&self, entries: &[(Ir, Ir)], focus: Option<&Focus>) -> Result<Vec<(AtomicValue, Sequence)>> {
        let (watch, guard) = (self.watch(), self.guard);
        let is_tight = move || guard.is_tight();
        let together = self.env.documents.together(&watch, &is_tight)?;
        let mut found: Vec<Option<(AtomicValue, Sequence)>> = vec![None; entries.len()];
        let branch = |((k, v), place): (&'_ (Ir, Ir), &mut Option<_>), mut join: Joining<'_>| {
            let mut evaluator = self.for_branch(join.lend());
            let key = evaluator.entry_key(k, focus)?;
            *place = Some((key, evaluator.eval(v, focus)?));
            Ok(())
        };
        let branch = &branch;
        let branches = entries
            .iter()
            .zip(&mut found)
            .map(|(entry, place)| Branch::new(move |join: Joining<'_>| branch((entry, &mut *place), join), None));
        together.run(&mut branches.collect::<Vec<_>>())?;
        Ok(found.into_iter().flatten().collect())
    }

    #[inline(never)]
    fn array_constructor(&mut self, square: bool, members: &[Ir], focus: Option<&Focus>) -> Result<Sequence> {
        let members = if square {
            members.iter().map(|m| self.eval(m, focus)).collect::<Result<Vec<_>>>()?
        } else {
            let mut out = Vec::new();
            for m in members {
                let value = self.eval(m, focus)?;
                self.spend(value.len())?;
                out.extend(value.iter().cloned().map(Sequence::one));
                self.check_length(out.len())?;
            }
            out
        };
        self.check_length(members.len())?;
        Ok(Sequence::one(Item::Array(nimloth_xdm::XdmArray::new(members))))
    }

    #[inline(never)]
    fn lookup_expression(&mut self, base: Option<&Ir>, key: &LookupKey, focus: Option<&Focus>) -> Result<Sequence> {
        let targets = match base {
            Some(b) => self.eval(b, focus)?,
            None => match focus {
                Some(f) => Sequence::one(f.item.clone()),
                None => return Err(Error::new("XPDY0002", "the context item for '?' is absent")),
            },
        };
        let keys = match key {
            LookupKey::Expr(e) => {
                let value = self.eval(e, focus)?;
                Some(self.atomize(&value)?)
            }
            _ => None,
        };
        if let [target] = targets.as_slice() {
            if let Some(value) = self.looked_up(target, key, keys.as_deref())? {
                return Ok(value);
            }
        }
        let mut out = Vec::new();
        for target in targets.iter() {
            self.lookup(target, key, keys.as_deref(), &mut out)?;
        }
        Ok(Sequence::from_vec(out))
    }

    /// The value for one key, which does not have to be copied. It takes the same steps.
    #[inline(never)]
    fn looked_up(&self, target: &Item, key: &LookupKey, keys: Option<&[AtomicValue]>) -> Result<Option<Sequence>> {
        let value = match target {
            Item::Map(map) => {
                let value = match (key, keys) {
                    (LookupKey::Name(name), _) => map.get(&AtomicValue::string(name.clone())),
                    (LookupKey::Integer(i), _) => map.get(&AtomicValue::integer(i.clone())),
                    (LookupKey::Expr(_), Some([key])) => {
                        self.spend(1)?;
                        map.get(key)
                    }
                    _ => return Ok(None),
                };
                value.cloned().unwrap_or_default()
            }
            Item::Array(array) => match (key, keys) {
                (LookupKey::Integer(i), _) => array_member(array, i)?.clone(),
                (LookupKey::Expr(_), Some([key])) => {
                    self.spend(1)?;
                    array_member(array, &self.array_index(&Sequence::from(key.clone()))?)?.clone()
                }
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        self.spend(value.len())?;
        self.check_length(value.len())?;
        Ok(Some(value))
    }
}

pub(super) fn duplicate_key(key: &AtomicValue) -> Error {
    Error::new("XQDY0137", format!("duplicate key {} in map constructor", key.string_value()))
}

impl Evaluator<'_> {
    /// One step of a lookup (§3.11.3.1) on a single map or array.
    fn lookup(&self, target: &Item, key: &LookupKey, keys: Option<&[AtomicValue]>, out: &mut Vec<Item>) -> Result<()> {
        match target {
            Item::Map(map) => match key {
                LookupKey::Wildcard => {
                    for (_, v) in map.entries() {
                        self.spend(1)?;
                        self.append(out, v)?;
                    }
                }
                LookupKey::Name(n) => {
                    if let Some(v) = map.get(&AtomicValue::string(n.clone())) {
                        self.append(out, v)?;
                    }
                }
                LookupKey::Integer(i) => {
                    if let Some(v) = map.get(&AtomicValue::integer(i.clone())) {
                        self.append(out, v)?;
                    }
                }
                LookupKey::Expr(_) => {
                    for k in keys.unwrap_or_default() {
                        self.spend(1)?;
                        if let Some(v) = map.get(k) {
                            self.append(out, v)?;
                        }
                    }
                }
            },
            Item::Array(array) => match key {
                LookupKey::Wildcard => {
                    for m in array.members() {
                        self.spend(1)?;
                        self.append(out, m)?;
                    }
                }
                LookupKey::Name(_) => {
                    return Err(Error::new("XPTY0004", "an array lookup requires an integer key"));
                }
                LookupKey::Integer(i) => self.append(out, array_member(array, i)?)?,
                LookupKey::Expr(_) => {
                    for k in keys.unwrap_or_default() {
                        self.spend(1)?;
                        let index = self.array_index(&Sequence::from(k.clone()))?;
                        self.append(out, array_member(array, &index)?)?;
                    }
                }
            },
            other => {
                return Err(Error::new(
                    "XPTY0004",
                    format!("the lookup operator applies to maps and arrays, not {}", other.describe()),
                ));
            }
        }
        Ok(())
    }
}
