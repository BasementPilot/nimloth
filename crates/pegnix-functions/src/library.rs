//! The function registry.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, OnceLock};

use pegnix_xdm::budget::sequence_cost;
use pegnix_xdm::{Error, PegnixCode, QName, Result, Sequence};

use crate::context::FunctionContext;
use crate::signature::FunctionSignature;

/// The Rust implementation of a function. Arguments have already been
/// converted according to the function conversion rules.
pub type NativeFunction = fn(&mut dyn FunctionContext, &[Sequence]) -> Result<Sequence>;

/// A function: its signature, implementation and properties.
pub struct FunctionDefinition {
    signature: FunctionSignature,
    implementation: NativeFunction,
    focus_dependent: bool,
    context_dependent: bool,
    unavailable: bool,
    constant_time: bool,
}

impl FunctionDefinition {
    /// Creates a definition.
    pub fn new(signature: FunctionSignature, implementation: NativeFunction) -> Self {
        Self {
            signature,
            implementation,
            focus_dependent: false,
            context_dependent: false,
            unavailable: false,
            constant_time: false,
        }
    }

    /// Marks an optional function this processor cannot provide: every call
    /// raises the implementation's error. The arguments are not converted,
    /// so that error takes precedence over errors in them (XPath 3.1
    /// §2.3.4 lets a processor choose which of several errors to raise).
    #[must_use]
    pub fn unavailable(mut self) -> Self {
        self.unavailable = true;
        self.context_dependent = true;
        self
    }

    /// Whether calls always fail (see [`FunctionDefinition::unavailable`]).
    pub fn is_unavailable(&self) -> bool {
        self.unavailable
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

    /// Invokes the implementation with converted arguments and takes steps
    /// for going through the arguments and the result.
    pub fn invoke(&self, ctx: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
        let walked = args.get(usize::from(self.constant_time)..).unwrap_or_default();
        ctx.budget().spend(walked.iter().fold(0u64, |sum, a| sum.saturating_add(sequence_cost(a))))?;
        let result = (self.implementation)(ctx, args)?;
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
        let entry = self.functions.entry(definition.name().clone()).or_default();
        let (min, max) = definition.signature.arity_range();
        let overlaps = entry.iter().any(|existing| {
            let (emin, emax) = existing.signature.arity_range();
            min <= emax.unwrap_or(usize::MAX) && emin <= max.unwrap_or(usize::MAX)
        });
        if overlaps {
            return Err(Error::pegnix(
                PegnixCode::InvalidArgument,
                format!("function {} is already registered with this arity", definition.name()),
            ));
        }
        entry.push(Arc::new(definition));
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
                    errors.push(Error::pegnix(
                        PegnixCode::InvalidArgument,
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

/// A function item implemented natively with captured arguments: calling
/// it calls `function` with the captured values followed by the supplied
/// arguments (converted to `params`). Used for function items returned by
/// built-in functions, such as those of `fn:random-number-generator`.
pub struct NativeClosure {
    /// The function name, if any.
    pub name: Option<pegnix_xdm::QName>,
    /// The parameter types of the supplied arguments.
    pub params: Vec<pegnix_xdm::types::SequenceType>,
    /// The result type.
    pub result: pegnix_xdm::types::SequenceType,
    /// Values passed before the supplied arguments.
    pub captured: Vec<pegnix_xdm::Sequence>,
    /// The implementation.
    pub function: NativeFunction,
}

impl std::fmt::Debug for NativeClosure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeClosure").field("arity", &self.params.len()).finish()
    }
}

impl pegnix_xdm::FunctionItem for NativeClosure {
    fn name(&self) -> Option<pegnix_xdm::QName> {
        self.name.clone()
    }

    fn arity(&self) -> usize {
        self.params.len()
    }

    fn parameter_types(&self) -> Vec<pegnix_xdm::types::SequenceType> {
        self.params.clone()
    }

    fn return_type(&self) -> pegnix_xdm::types::SequenceType {
        self.result.clone()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn detach_items(&mut self) -> Vec<pegnix_xdm::Item> {
        std::mem::take(&mut self.captured).into_iter().flat_map(|mut s| s.take_items()).collect()
    }
}

impl Drop for NativeClosure {
    fn drop(&mut self) {
        pegnix_xdm::drop_items(pegnix_xdm::FunctionItem::detach_items(self));
    }
}
