//! The function registry.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, OnceLock};

use nimloth_xdm::budget::sequence_cost;
use nimloth_xdm::stack::StackGuard;
use nimloth_xdm::{Error, Item, NimlothCode, QName, Result, Sequence, WorkBudget, XdmArray, XdmMap};

use crate::context::FunctionContext;
use crate::signature::FunctionSignature;

/// The Rust implementation of a function. Arguments have already been
/// converted according to the function conversion rules.
pub type NativeFunction = fn(&mut dyn FunctionContext, &[Sequence]) -> Result<Sequence>;

/// Like [`NativeFunction`], with data of its own: a function declared in
/// another language, such as that of an `xsl:function`.
pub type HostFunction = dyn Fn(&mut dyn FunctionContext, &[Sequence]) -> Result<Sequence> + Send + Sync;

#[derive(Clone)]
enum Implementation {
    Native(NativeFunction),
    Host(Arc<HostFunction>),
}

/// A function: its signature, implementation and properties.
#[derive(Clone)]
pub struct FunctionDefinition {
    signature: FunctionSignature,
    implementation: Implementation,
    focus_dependent: bool,
    context_dependent: bool,
    constant_time: bool,
    /// The argument that becomes a part of the result as it is.
    stored: Option<usize>,
    host: bool,
    number: Option<usize>,
    declared: bool,
    looked_up: Option<Arc<FunctionDefinition>>,
    referred: Option<Arc<FunctionDefinition>>,
    never_found: bool,
}

impl FunctionDefinition {
    /// Creates a definition.
    pub fn new(signature: FunctionSignature, implementation: NativeFunction) -> Self {
        Self::with(signature, Implementation::Native(implementation))
    }

    /// Creates the definition of a function of the host language. Calls are
    /// never evaluated at compile time.
    pub fn of_host(signature: FunctionSignature, implementation: Arc<HostFunction>) -> Self {
        Self { host: true, ..Self::with(signature, Implementation::Host(implementation)) }
    }

    /// Creates the definition of a function that is only declared: the
    /// [`FunctionHost`](crate::FunctionHost) of an evaluation answers the calls.
    pub fn declaration(signature: FunctionSignature) -> Self {
        Self::indexed_declaration(signature, 0)
    }

    /// The same for one of several functions, with its
    /// [index](crate::FunctionCall::index).
    fn indexed_declaration(signature: FunctionSignature, index: usize) -> Self {
        let name = signature.name.clone();
        Self::checked(signature, move |context, arguments| {
            let Some(host) = context.function_host() else {
                return Err(Error::new("XPDY0002", format!("nothing answers the calls of the function {name}")));
            };
            host.call(&crate::FunctionCall::new(&name, arguments, context.budget()).with_index(index))
        })
    }

    /// Creates the definition of a function that a closure answers, which knows
    /// nothing but its arguments.
    pub fn closure(
        signature: FunctionSignature,
        function: impl Fn(&[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
    ) -> Self {
        Self::checked(signature, move |_, arguments| function(arguments))
    }

    /// A function whose result may not be of the declared type.
    fn checked(
        signature: FunctionSignature,
        function: impl Fn(&mut dyn FunctionContext, &[Sequence]) -> Result<Sequence> + Send + Sync + 'static,
    ) -> Self {
        let (name, result) = (signature.name.clone(), signature.return_type.clone());
        let call = move |context: &mut dyn FunctionContext, arguments: &[Sequence]| {
            let value = function(context, arguments)?;
            if result.matches_within(&value, context.budget())? {
                return Ok(value);
            }
            Err(Error::new("XPTY0004", format!("the result of {name} is not of the type {result}")))
        };
        Self::of_host(signature, Arc::new(call))
    }

    /// Whether this is a function of the host language.
    pub fn is_of_host(&self) -> bool {
        self.host
    }

    /// Gives the function a number by which the host knows it. The evaluator
    /// can then leave it to the host to call the function if that is the last
    /// step of an evaluation.
    #[must_use]
    pub fn numbered(mut self, number: usize) -> Self {
        self.number = Some(number);
        self
    }

    /// The number that the host gave to the function.
    pub fn number(&self) -> Option<usize> {
        self.number
    }

    /// What `fn:function-lookup` finds instead.
    #[must_use]
    pub fn when_looked_up(mut self, definition: FunctionDefinition) -> Self {
        self.looked_up = Some(Arc::new(definition));
        self
    }

    /// What `name#arity` stands for instead.
    #[must_use]
    pub fn when_referred(mut self, definition: FunctionDefinition) -> Self {
        self.referred = Some(Arc::new(definition));
        self
    }

    /// The definition for the function items of `name#arity`.
    pub fn referred(self: Arc<Self>) -> Arc<Self> {
        self.referred.clone().unwrap_or(self)
    }

    /// Marks a function that a program declares. Its body takes the steps for what it does with the
    /// arguments, so that passing them on takes none.
    #[must_use]
    pub fn declared(mut self) -> Self {
        self.declared = true;
        self
    }

    /// Hides the function from `fn:function-lookup`.
    #[must_use]
    pub fn never_found(mut self) -> Self {
        self.never_found = true;
        self
    }

    /// The definition for the function items of `fn:function-lookup`.
    pub fn found(self: Arc<Self>) -> Option<Arc<Self>> {
        if self.never_found { None } else { Some(self.looked_up.clone().unwrap_or(self)) }
    }

    fn with(signature: FunctionSignature, implementation: Implementation) -> Self {
        Self {
            host: false,
            number: None,
            declared: false,
            signature,
            implementation,
            focus_dependent: false,
            context_dependent: false,
            constant_time: false,
            stored: None,
            looked_up: None,
            referred: None,
            never_found: false,
        }
    }

    /// Marks the function as depending on the focus (context item,
    /// position or size), which prevents constant folding.
    #[must_use]
    pub fn focus_dependent(mut self) -> Self {
        self.focus_dependent = true;
        self
    }

    /// Marks the function as depending on the dynamic context beyond the
    /// focus (current date/time, implicit timezone), which prevents
    /// constant folding.
    #[must_use]
    pub fn context_dependent(mut self) -> Self {
        self.context_dependent = true;
        self
    }

    /// Whether the function reads the dynamic context (other than focus).
    pub fn is_context_dependent(&self) -> bool {
        self.context_dependent
    }

    /// Marks a function that does not go through its first argument, so that
    /// the size of that argument and of the result take no steps.
    #[must_use]
    pub fn constant_time(mut self) -> Self {
        self.constant_time = true;
        self
    }

    /// Marks a function that only puts this argument, counted from 0, into a map or an array. It takes one step
    /// then, whatever its size.
    #[must_use]
    pub(crate) fn storing(mut self, argument: usize) -> Self {
        self.stored = Some(argument);
        self
    }

    /// Invokes the implementation with converted arguments and takes steps
    /// for going through the arguments and the result.
    pub fn invoke(&self, ctx: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
        // Functions of a program get their arguments as they are.
        if self.declared {
            ctx.budget().spend(1)?;
            return match &self.implementation {
                Implementation::Native(f) => f(ctx, args),
                Implementation::Host(f) => f(ctx, args),
            };
        }
        let cost = |(i, argument): (usize, &Sequence)| match self.stored {
            Some(stored) if stored == i => u64::from(!argument.is_empty()),
            _ => sequence_cost(argument),
        };
        let walked = args.iter().enumerate().skip(usize::from(self.constant_time));
        ctx.budget().spend(walked.map(cost).fold(0, u64::saturating_add))?;
        let result = match &self.implementation {
            Implementation::Native(f) => f(ctx, args)?,
            Implementation::Host(f) => f(ctx, args)?,
        };
        if !self.constant_time {
            ctx.budget().spend(sequence_cost(&result))?;
            ctx.limits().check_sequence_length(result.len())?;
        }
        Ok(result)
    }

    /// The signature.
    pub fn signature(&self) -> &FunctionSignature {
        &self.signature
    }

    /// The expanded name.
    pub fn name(&self) -> &QName {
        &self.signature.name
    }

    /// Whether the function reads the focus.
    pub fn is_focus_dependent(&self) -> bool {
        self.focus_dependent
    }
}

impl fmt::Debug for FunctionDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.signature)
    }
}

/// A set of functions keyed by expanded name and arity.
#[derive(Default, Clone)]
pub struct FunctionLibrary {
    functions: HashMap<QName, Vec<Arc<FunctionDefinition>>>,
    /// Names whose functions were taken away.
    blocked: HashSet<QName>,
    /// How many functions were declared for hosts.
    declared: usize,
}

impl std::fmt::Debug for FunctionLibrary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FunctionLibrary").field("names", &self.functions.len()).finish_non_exhaustive()
    }
}

impl FunctionLibrary {
    /// An empty library.
    pub fn new() -> Self {
        Self::default()
    }

    /// The shared standard library (`fn:` namespace).
    pub fn standard() -> Arc<FunctionLibrary> {
        static STANDARD: OnceLock<Arc<FunctionLibrary>> = OnceLock::new();
        STANDARD
            .get_or_init(|| {
                let mut library = FunctionLibrary::new();
                crate::builtins::register_all(&mut library);
                Arc::new(library)
            })
            .clone()
    }

    /// Registers a function. Fails if a function with the same name accepts
    /// an overlapping arity.
    pub fn register(&mut self, definition: FunctionDefinition) -> Result<()> {
        self.register_as(definition.name().clone(), definition)
    }

    /// Registers a function that expressions call by another name than its own.
    ///
    /// # Errors
    ///
    /// Those of [`register`](Self::register).
    pub fn register_as(&mut self, name: QName, definition: FunctionDefinition) -> Result<()> {
        let entry = self.functions.entry(name).or_default();
        let (min, max) = definition.signature.arity_range();
        let overlaps = entry.iter().any(|existing| {
            let (emin, emax) = existing.signature.arity_range();
            min <= emax.unwrap_or(usize::MAX) && emin <= max.unwrap_or(usize::MAX)
        });
        if overlaps {
            return Err(Error::nimloth(
                NimlothCode::InvalidArgument,
                format!("function {} is already registered with this arity", definition.name()),
            ));
        }
        entry.push(Arc::new(definition));
        Ok(())
    }

    /// Registers a [declaration](FunctionDefinition::declaration). Its
    /// [index](crate::FunctionCall::index) is the number of those before.
    ///
    /// # Errors
    ///
    /// Those of [`register`](Self::register). The function then does not count.
    pub fn declare(&mut self, signature: FunctionSignature) -> Result<()> {
        self.register(FunctionDefinition::indexed_declaration(signature, self.declared))?;
        self.declared += 1;
        Ok(())
    }

    /// Finds the function with `name` accepting `arity` arguments.
    pub fn lookup(&self, name: &QName, arity: usize) -> Option<Arc<FunctionDefinition>> {
        self.functions.get(name)?.iter().find(|f| f.signature.accepts_arity(arity)).cloned()
    }

    /// Whether any function with `name` exists (regardless of arity).
    pub fn contains_name(&self, name: &QName) -> bool {
        self.functions.contains_key(name)
    }

    /// Takes away all functions with `name`, as if they did not exist. Returns
    /// whether there were any.
    pub fn block(&mut self, name: &QName) -> bool {
        let was_there = self.functions.remove(name).is_some();
        if was_there {
            self.blocked.insert(name.clone());
        }
        was_there
    }

    /// Whether the specifications have a function with `name` that Nimloth does
    /// not have yet.
    pub fn is_missing(&self, name: &QName) -> bool {
        !self.contains_name(name) && !self.blocked.contains(name) && crate::is_specified_function(name)
    }

    /// Iterates over all definitions.
    pub fn iter(&self) -> impl Iterator<Item = &Arc<FunctionDefinition>> {
        self.functions.values().flatten()
    }

    /// Adds every function of `other` that does not clash with an existing
    /// one; returns the clashes as errors.
    pub fn extend(&mut self, other: &FunctionLibrary) -> Vec<Error> {
        let mut errors = Vec::new();
        for defs in other.functions.values() {
            for def in defs {
                let entry = self.functions.entry(def.name().clone()).or_default();
                let (min, max) = def.signature.arity_range();
                if entry.iter().any(|e| {
                    let (emin, emax) = e.signature.arity_range();
                    min <= emax.unwrap_or(usize::MAX) && emin <= max.unwrap_or(usize::MAX)
                }) {
                    errors.push(Error::nimloth(
                        NimlothCode::InvalidArgument,
                        format!("function {} is already registered", def.name()),
                    ));
                } else {
                    entry.push(def.clone());
                }
            }
        }
        errors
    }
}

/// What calls the function of a [`HostClosure`].
pub type HostCall =
    dyn Fn(&mut dyn FunctionContext, &nimloth_xdm::Item, Vec<Sequence>) -> Result<Sequence> + Send + Sync;

/// A function item that its host language calls: one that has left the
/// program it belongs to.
pub struct HostClosure {
    /// The function, unless it is being destroyed.
    function: Option<nimloth_xdm::Item>,
    call: Arc<HostCall>,
}

impl HostClosure {
    /// Wraps `function`.
    pub fn new(function: nimloth_xdm::Item, call: Arc<HostCall>) -> Self {
        Self { function: Some(function), call }
    }

    /// Wraps the functions in a value that leaves the program it belongs to,
    /// also those in maps and arrays. `call` gives what calls them; functions
    /// that were wrapped before stay as they are.
    ///
    /// # Errors
    ///
    /// Those of `call`, and exceeded limits.
    pub fn export(
        value: Sequence,
        guard: &StackGuard,
        budget: &WorkBudget,
        call: &dyn Fn() -> Result<Arc<HostCall>>,
    ) -> Result<Sequence> {
        Ok(Export { guard, budget, call }.sequence(&value)?.unwrap_or(value))
    }

    /// Whether there is one of these in a value, also in maps, arrays and what functions hold. Where many parts of
    /// a value are the same, looking at all of them could take forever: then the answer is that there can be one.
    pub fn is_in(value: &Sequence) -> bool {
        const MOST: usize = 1 << 20;
        let mut looked_at = 0;
        let mut open: Vec<&Item> = value.iter().collect();
        while let Some(item) = open.pop() {
            match item {
                Item::Atomic(_) | Item::Node(_) => continue,
                Item::Function(function) if function.as_any().is::<HostClosure>() => return true,
                Item::Function(function) => open.extend(function.held_items()),
                Item::Array(array) => open.extend(array.members().into_iter().flat_map(|value| value.iter())),
                Item::Map(map) => open.extend(map.entries().flat_map(|(_, value)| value.iter())),
            }
            looked_at += 1;
            if looked_at > MOST {
                return true;
            }
        }
        false
    }

    /// Calls the function.
    ///
    /// # Errors
    ///
    /// Those of the function.
    pub fn call(&self, context: &mut dyn FunctionContext, arguments: Vec<Sequence>) -> Result<Sequence> {
        match &self.function {
            Some(function) => (self.call)(context, function, arguments),
            None => Ok(Sequence::empty()),
        }
    }

    fn inner(&self) -> Option<&dyn nimloth_xdm::FunctionItem> {
        match &self.function {
            Some(nimloth_xdm::Item::Function(function)) => Some(function.as_ref()),
            _ => None,
        }
    }
}

/// Wraps the functions of a value; the results are `None` if nothing changes.
struct Export<'a> {
    guard: &'a StackGuard,
    budget: &'a WorkBudget,
    call: &'a dyn Fn() -> Result<Arc<HostCall>>,
}

impl Export<'_> {
    fn sequence(&self, value: &Sequence) -> Result<Option<Sequence>> {
        if self.guard.exhausted() {
            return Err(Error::dynamic_limit_of(nimloth_xdm::LimitKind::Depth, "a value is nested too deeply"));
        }
        self.budget.spend(value.len() as u64)?;
        let mut out: Option<Vec<Item>> = None;
        for (index, item) in value.iter().enumerate() {
            if let Some(item) = self.item(item)? {
                out.get_or_insert_with(|| value.as_slice().to_vec())[index] = item;
            }
        }
        Ok(out.map(Sequence::from_vec))
    }

    fn item(&self, item: &Item) -> Result<Option<Item>> {
        match item {
            Item::Function(function) if function.as_any().is::<HostClosure>() => Ok(None),
            Item::Function(_) => Ok(Some(Item::Function(Arc::new(HostClosure::new(item.clone(), (self.call)()?))))),
            Item::Array(array) => {
                let mut out: Option<Vec<Sequence>> = None;
                for (index, member) in array.members().iter().enumerate() {
                    if let Some(member) = self.sequence(member)? {
                        out.get_or_insert_with(|| array.members().to_vec())[index] = member;
                    }
                }
                Ok(out.map(|members| Item::Array(XdmArray::new(members))))
            }
            Item::Map(map) => {
                let mut out: Option<XdmMap> = None;
                for (key, value) in map.entries() {
                    if let Some(value) = self.sequence(value)? {
                        out.get_or_insert_with(|| map.clone()).insert(key.clone(), value);
                    }
                }
                Ok(out.map(Item::Map))
            }
            _ => Ok(None),
        }
    }
}

impl std::fmt::Debug for HostClosure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("HostClosure").field(&self.function).finish()
    }
}

impl nimloth_xdm::FunctionItem for HostClosure {
    fn name(&self) -> Option<nimloth_xdm::QName> {
        self.inner()?.name()
    }

    fn arity(&self) -> usize {
        self.inner().map_or(0, nimloth_xdm::FunctionItem::arity)
    }

    fn parameter_types(&self) -> Vec<nimloth_xdm::types::SequenceType> {
        self.inner().map(nimloth_xdm::FunctionItem::parameter_types).unwrap_or_default()
    }

    fn return_type(&self) -> nimloth_xdm::types::SequenceType {
        self.inner().map_or_else(nimloth_xdm::types::SequenceType::any, nimloth_xdm::FunctionItem::return_type)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn detach_items(&mut self) -> Vec<nimloth_xdm::Item> {
        self.function.take().into_iter().collect()
    }
}

impl Drop for HostClosure {
    fn drop(&mut self) {
        nimloth_xdm::drop_items(nimloth_xdm::FunctionItem::detach_items(self));
    }
}

/// A function item implemented natively with captured arguments: calling
/// it calls `function` with the captured values followed by the supplied
/// arguments (converted to `params`). Used for function items returned by
/// built-in functions, such as those of `fn:random-number-generator`.
pub struct NativeClosure {
    /// The function name, if any.
    pub name: Option<nimloth_xdm::QName>,
    /// The parameter types of the supplied arguments.
    pub params: Vec<nimloth_xdm::types::SequenceType>,
    /// The result type.
    pub result: nimloth_xdm::types::SequenceType,
    /// Values passed before the supplied arguments.
    pub captured: Vec<nimloth_xdm::Sequence>,
    /// The implementation.
    pub function: NativeFunction,
}

impl std::fmt::Debug for NativeClosure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeClosure").field("arity", &self.params.len()).finish()
    }
}

impl nimloth_xdm::FunctionItem for NativeClosure {
    fn name(&self) -> Option<nimloth_xdm::QName> {
        self.name.clone()
    }

    fn arity(&self) -> usize {
        self.params.len()
    }

    fn parameter_types(&self) -> Vec<nimloth_xdm::types::SequenceType> {
        self.params.clone()
    }

    fn return_type(&self) -> nimloth_xdm::types::SequenceType {
        self.result.clone()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn held_items(&self) -> Vec<&nimloth_xdm::Item> {
        self.captured.iter().flat_map(|value| value.iter()).collect()
    }

    fn detach_items(&mut self) -> Vec<nimloth_xdm::Item> {
        std::mem::take(&mut self.captured).into_iter().flat_map(|mut s| s.take_items()).collect()
    }
}

impl Drop for NativeClosure {
    fn drop(&mut self) {
        nimloth_xdm::drop_items(nimloth_xdm::FunctionItem::detach_items(self));
    }
}
