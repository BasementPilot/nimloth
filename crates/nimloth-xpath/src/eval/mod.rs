//! The tree-walking evaluator over the compiled IR.
//!
//! Evaluation is explicit about its context: the focus is passed down as a
//! parameter, local variables live in a slot vector owned by the
//! [`Evaluator`], and there is no global mutable state.

mod beside;
mod call;
mod compare;
mod construct;
pub(crate) mod function;
mod index;
pub(crate) mod joint;
mod ops;
mod order;
pub(crate) mod parts;
pub(crate) mod path;
mod places;
pub(crate) use places::is_calculated;
mod query;
mod range;
pub(crate) mod reading;
pub(crate) mod short;
mod stream;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::{EvaluationLimits, convert_argument};
use nimloth_xdm::atomic::{cast, cast_string_to_qname};
use nimloth_xdm::budget::{atomic_cost, cast_cost};
use nimloth_xdm::schema::ValueContext;
use nimloth_xdm::stack::StackGuard;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{AtomicType, AtomicValue, Atoms, Error, Item, Result, Sequence, WorkBudget};

use crate::ast::CastTarget;
use crate::compile::ir::{Ir, IrKind};
use crate::static_context::StaticContext;

/// The focus: context item, position and size (XPath 3.1 §2.1.2).
#[derive(Clone, Debug)]
pub struct Focus {
    /// The context item.
    pub item: Item,
    /// The context position, counted from 1.
    pub position: usize,
    /// The context size.
    pub size: usize,
}

impl Focus {
    /// A focus on one item alone.
    pub fn on(item: Item) -> Self {
        Self { item, position: 1, size: 1 }
    }
}

/// What evaluation needs of the static context of an expression. Functions
/// keep that of the expression they come from.
#[derive(Clone)]
pub(crate) struct StaticPart {
    pub namespaces: HashMap<String, String>,
    pub default_element_namespace: Option<String>,
    pub base_uri: Option<String>,
    /// User-defined types (for constructor functions looked up by name).
    pub schema: Option<Arc<dyn nimloth_xdm::SchemaComponents>>,
    /// The function library (for `fn:function-lookup`).
    pub functions: Arc<nimloth_functions::FunctionLibrary>,
    /// Decimal formats for `fn:format-number`.
    pub decimal_formats: HashMap<Option<nimloth_xdm::QName>, nimloth_functions::DecimalFormat>,
    /// The default collation URI.
    pub default_collation: String,
    /// The default collation when it is not the codepoint collation.
    pub collation: Option<nimloth_functions::Collation>,
    /// Collation URIs declared by the host, mapped to supported ones.
    pub collations: HashMap<String, String>,
    /// What the prolog of an XQuery module set.
    pub settings: crate::static_context::QuerySettings,
    /// The XQuery module the expression is part of.
    pub module: Option<Arc<crate::static_context::ModuleSource>>,
    /// Which characters strings can have.
    pub xml_version: nimloth_xdm::XmlVersion,
}

impl std::fmt::Debug for StaticPart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaticPart").field("base_uri", &self.base_uri).finish_non_exhaustive()
    }
}

impl StaticPart {
    pub(crate) fn new(context: &StaticContext) -> Self {
        Self {
            namespaces: context.namespaces().clone(),
            default_element_namespace: context.default_element_namespace().map(str::to_owned),
            base_uri: context.base_uri().map(str::to_owned),
            schema: context.schema().cloned(),
            functions: context.functions().clone(),
            decimal_formats: context.decimal_formats().clone(),
            default_collation: context.default_collation().to_owned(),
            collation: context.default_collation_object(),
            collations: context.collations().clone(),
            settings: *context.settings(),
            module: context.module().cloned(),
            xml_version: context.xml_version(),
        }
    }
}

/// Where the values of external variables come from, by index.
pub(crate) type Externals<'a> = dyn Fn(usize) -> Result<Sequence> + 'a;

/// Everything the evaluator needs besides the IR.
pub(crate) struct Environment<'a> {
    pub externals: &'a Externals<'a>,
    pub limits: &'a EvaluationLimits,
    /// Where every part of the evaluation takes its steps from.
    pub budget: &'a WorkBudget,
    /// Minutes east of UTC.
    pub implicit_timezone: i16,
    /// Stable for the whole evaluation (F&O §9: current-dateTime).
    pub clock: &'a nimloth_functions::Clock,
    /// What answers the calls of functions that were only declared.
    pub functions: Option<&'a dyn nimloth_functions::FunctionHost>,
    /// The same if there is none of this evaluation alone.
    pub shared_functions: Option<&'a nimloth_functions::SharedFunctionHost>,
    /// External resources (absent during constant folding).
    pub resources: Option<&'a nimloth_functions::Resources>,
    /// Receives the output of `fn:trace`.
    pub trace: Option<&'a crate::expression::TraceHandler>,
    /// Documents loaded by `fn:doc` during this evaluation, and indexes of sequences.
    pub documents: &'a Documents,
    /// The language the expression is part of.
    pub host: Option<&'a Rc<dyn Host>>,
}

/// What one evaluation remembers.
#[derive(Debug, Default)]
pub struct Documents {
    by_uri: std::cell::RefCell<HashMap<String, nimloth_xdm::Node>>,
    /// Those that other evaluations of the same program have as well.
    shared: std::cell::OnceCell<SharedDocuments>,
    indexes: index::Indexes,
    steps: index::Steps,
    kept: index::KeptValues,
    counted: index::Counted,
    lists: beside::Lists,
    places: index::PlacesOfValues,
    reading: reading::Reading,
}

/// Documents by the URIs that they were asked for with, for several evaluations.
pub type SharedDocuments = Arc<std::sync::Mutex<HashMap<String, nimloth_xdm::Node>>>;

impl Documents {
    /// Shares the documents that `fn:doc` found so far, and those that it will find, with everybody who has
    /// `shared`: a URI stands for the same document in all of them.
    pub fn share(&self, shared: &SharedDocuments) {
        if self.shared.set(Arc::clone(shared)).is_ok() {
            let mut known = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            for (uri, node) in self.by_uri.borrow().iter() {
                known.entry(uri.clone()).or_insert_with(|| node.clone().detached());
            }
        }
    }

    fn cached(&self, uri: &str) -> Option<nimloth_xdm::Node> {
        if let Some(node) = self.by_uri.borrow().get(uri) {
            return Some(node.clone());
        }
        let shared = self.shared.get()?.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let node = shared.get(uri)?.clone().detached();
        self.by_uri.borrow_mut().insert(uri.to_owned(), node.clone());
        Some(node)
    }

    fn cache(&self, uri: &str, mut node: nimloth_xdm::Node) {
        if let Some(shared) = self.shared.get() {
            let mut shared = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            node = shared.entry(uri.to_owned()).or_insert(node).clone().detached();
        }
        self.by_uri.borrow_mut().insert(uri.to_owned(), node);
    }
}

/// A language that evaluates XPath expressions as parts of its programs.
pub trait Host: 'static {
    /// The state of the program for the functions of the language.
    fn state(self: Rc<Self>) -> Rc<dyn std::any::Any>;
    /// Changes a document just loaded by `fn:doc` or `fn:collection`.
    ///
    /// # Errors
    ///
    /// Any error ends the call of the function.
    fn prepare_document(&self, document: nimloth_xdm::Node) -> Result<nimloth_xdm::Node> {
        Ok(document)
    }
    /// A function such as `fn:unparsed-text` looks for the text at an absolute URI, and again when it `has_read` it.
    ///
    /// # Errors
    ///
    /// Any error ends the call of the function.
    fn reads_text(&self, uri: &str, has_read: bool) -> Result<()> {
        let _ = (uri, has_read);
        Ok(())
    }
    /// The processor for `fn:transform`; `given` is that of the resources.
    fn transformer(
        &self,
        given: Option<Arc<dyn nimloth_functions::Transformer>>,
    ) -> Option<Arc<dyn nimloth_functions::Transformer>> {
        given
    }
    /// The processor for `fn:load-xquery-module`; `given` is that of the
    /// resources.
    fn module_loader(
        &self,
        given: Option<Arc<dyn nimloth_functions::ModuleLoader>>,
    ) -> Option<Arc<dyn nimloth_functions::ModuleLoader>> {
        given
    }
    /// A value whose functions can be called from outside of the program.
    ///
    /// # Errors
    ///
    /// Exceeded limits.
    fn export(&self, value: Sequence) -> Result<Sequence> {
        Ok(value)
    }
    /// A validated copy of a document or element (XQuery 3.1 §3.21).
    ///
    /// # Errors
    ///
    /// Those of invalid nodes. Without support for it, `XQST0075`.
    fn validate(
        &self,
        node: &nimloth_xdm::Node,
        how: &crate::ast::query::ValidationMode,
        schema: Option<&Arc<dyn nimloth_xdm::SchemaComponents>>,
    ) -> Result<nimloth_xdm::Node> {
        let _ = (node, how, schema);
        Err(Error::new("XQST0075", "there is no validation"))
    }
    /// A node of a streamed document starts, or with `left` it was passed. Only
    /// for those documents where the program wants to know this.
    ///
    /// # Errors
    ///
    /// Any error ends the evaluation.
    fn watch(self: Rc<Self>, node: &nimloth_xdm::Node, left: bool) -> Result<()> {
        let _ = (node, left);
        Ok(())
    }
    /// Clears what the language adds to the dynamic context for the call of a
    /// function item, and returns it for [`Host::end_call`].
    fn begin_call(&self) -> Rc<dyn std::any::Any> {
        Rc::new(())
    }
    /// Restores what [`Host::begin_call`] returned.
    fn end_call(&self, state: Rc<dyn std::any::Any>) {
        let _ = state;
    }
    /// The state that belongs to the expression that is being evaluated, for
    /// [`Host::change_situation`].
    fn situation(&self) -> Box<dyn std::any::Any> {
        Box::new(())
    }
    /// Goes on with another expression, which had this state, and leaves that of
    /// the present one there.
    fn change_situation(&self, situation: &mut dyn std::any::Any) {
        let _ = situation;
    }
}

pub(crate) struct Evaluator<'a> {
    env: &'a Environment<'a>,
    /// The static context of the function being evaluated.
    pub(crate) stat: Arc<StaticPart>,
    /// The context item of the whole expression.
    pub(crate) initial: Option<Item>,
    locals: Vec<Sequence>,
    pub(crate) depth: usize,
    /// Set once a path visit had to be given up because of nested context
    /// nodes: later visits that could fail the same way are not tried, so
    /// nested predicates cannot multiply the repeated work.
    pub(crate) nested_contexts: bool,
    /// Set while items are visited that come from a document that is being
    /// read, so that their number is not known.
    pub(crate) passing: bool,
    /// What is shared with other branches that need the same content.
    pub(crate) join: joint::Joining<'a>,
    pub(crate) guard: nimloth_xdm::stack::StackGuard,
}

/// Evaluates a closed constant expression at compile time.
pub(crate) fn evaluate_constant(ir: &Ir, stat: &Arc<StaticPart>, budget: &WorkBudget) -> Result<Sequence> {
    let limits = EvaluationLimits::default().max_sequence_length(100_000).max_string_length(1 << 20);
    // Folding never evaluates context-dependent expressions (see fold.rs),
    // so the timezone used here is an irrelevant placeholder.
    let env = Environment {
        externals: &|_| Err(Error::new("XPDY0002", "variables have no value yet")),
        limits: &limits,
        budget,
        implicit_timezone: 0,
        clock: &nimloth_functions::Clock::absent(),
        functions: None,
        shared_functions: None,
        resources: None,
        trace: None,
        documents: &Documents::default(),
        host: None,
    };
    let guard = StackGuard::new(env.limits.max_stack_bytes);
    Evaluator::new(&env, Arc::clone(stat), 0, guard).eval(ir, None)
}

impl<'a> Evaluator<'a> {
    pub(crate) fn new(env: &'a Environment<'a>, stat: Arc<StaticPart>, slots: usize, guard: StackGuard) -> Self {
        Self {
            env,
            stat,
            initial: None,
            locals: vec![Sequence::empty(); slots],
            depth: 0,
            nested_contexts: false,
            passing: false,
            join: joint::Joining::alone(),
            guard,
        }
    }

    /// An evaluator for a part of the expression that may read at the same time as
    /// others.
    fn for_branch<'b>(&'b self, join: joint::Joining<'b>) -> Evaluator<'b> {
        Evaluator {
            env: self.env,
            stat: Arc::clone(&self.stat),
            initial: self.initial.clone(),
            locals: self.locals.clone(),
            depth: self.depth,
            nested_contexts: self.nested_contexts,
            passing: self.passing,
            join,
            guard: self.guard,
        }
    }

    pub(crate) fn eval(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        self.enter(ir)?;
        let result = match self.env.budget.spend(1) {
            Ok(()) => self.eval_inner(ir, focus),
            Err(e) => Err(e),
        };
        let result = result.map_err(|e| e.with_span(ir.span));
        self.depth -= 1;
        result
    }

    /// Counts a level of nesting, which the caller takes back.
    fn enter(&mut self, ir: &Ir) -> Result<()> {
        if self.depth >= self.env.limits.max_depth || self.guard.exhausted() {
            let message = match self.guard.exhausted() {
                true => "the evaluation is nested too deeply for its stack".to_owned(),
                false => format!("evaluation depth exceeds {}", self.env.limits.max_depth),
            };
            return Err(Error::dynamic_limit_of(nimloth_xdm::LimitKind::Depth, message).with_span(ir.span));
        }
        self.depth += 1;
        Ok(())
    }

    pub(super) fn ebv(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<bool> {
        // A path of axis steps yields nodes: its EBV is non-emptiness.
        if let Some(nonempty) = self.nonempty_path(ir, focus)? {
            return Ok(nonempty);
        }
        self.eval(ir, focus)?.effective_boolean_value()
    }

    /// Takes steps from the budget of the evaluation.
    pub(super) fn spend(&self, steps: usize) -> Result<()> {
        self.env.budget.spend_items(steps)
    }

    /// Appends the items of `value` to a result under construction.
    pub(super) fn append(&self, out: &mut Vec<Item>, value: &Sequence) -> Result<()> {
        self.spend(value.len())?;
        out.extend(value.iter().cloned());
        self.check_length(out.len())
    }

    /// The atomized value, within the limits.
    pub(super) fn atomize(&self, value: &Sequence) -> Result<Atoms> {
        value.atoms_within(self.env.budget, self.env.limits.max_sequence_length)
    }

    /// Applies the function conversion rules.
    pub(super) fn convert(&self, value: Sequence, ty: &SequenceType) -> Result<Sequence> {
        convert_argument(value, ty, self.env.limits, self.env.budget)
    }

    /// The atomized value of an operand that takes at most one item.
    pub(super) fn single_atomic(&self, seq: Sequence, what: &str) -> Result<Option<AtomicValue>> {
        // Fast path without allocation for the common cases.
        let seq = match seq.into_one() {
            Ok(Item::Atomic(value)) => {
                self.env.budget.spend(atomic_cost(&value))?;
                return Ok(Some(value));
            }
            Ok(Item::Node(n)) if !n.document().is_typed() => {
                let value = n.untyped_value_within(self.env.budget)?;
                self.env.budget.spend(atomic_cost(&value))?;
                return Ok(Some(value));
            }
            Ok(item) => Sequence::one(item),
            Err(seq) if seq.is_empty() => return Ok(None),
            Err(seq) => seq,
        };
        let mut atoms = self.atomize(&seq)?;
        match atoms.len() {
            0 => Ok(None),
            1 => Ok(atoms.pop()),
            n => Err(Error::new("XPTY0004", format!("{what} requires a single item, got a sequence of {n} items"))),
        }
    }

    /// The value of a constant or a variable that is one atomic value, without a copy, and the steps that the
    /// evaluation takes.
    pub(super) fn at_hand<'v>(&'v self, ir: &'v Ir) -> Option<(&'v AtomicValue, u64)> {
        let value = match &ir.kind {
            IrKind::Const(value) => value.as_slice(),
            IrKind::LocalVar { slot, .. } => self.locals.get(*slot)?.as_slice(),
            _ => return None,
        };
        match value {
            [Item::Atomic(value)] if self.depth < self.env.limits.max_depth => Some((value, 1 + atomic_cost(value))),
            _ => None,
        }
    }

    pub(super) fn set_local(&mut self, slot: usize, value: Sequence) {
        if slot >= self.locals.len() {
            self.locals.resize(slot + 1, Sequence::empty());
        }
        self.locals[slot] = value;
    }

    pub(super) fn check_length(&self, len: usize) -> Result<()> {
        self.env.limits.check_sequence_length(len)
    }

    /// Dispatches on the IR node. Every arm delegates to a separate method
    /// so that this frame, which is on the stack once per nesting level,
    /// stays small (important for deep expressions in debug builds).
    fn eval_inner(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        use IrKind::*;
        match &ir.kind {
            FocusFunctionRef { .. }
            | InlineFunction { .. }
            | DynamicCall { .. }
            | MapConstructor(_)
            | ArrayConstructor { .. }
            | Lookup { .. } => self.eval_function_kind(ir, focus),
            Query(query) => self.query(query, focus),
            Const(value) => Ok((**value).clone()),
            LocalVar { slot, .. } => Ok(self.locals.get(*slot).cloned().unwrap_or_default()),
            ExternalVar { index, .. } => {
                self.env.documents.kept.note_variable();
                (self.env.externals)(*index)
            }
            Compatible(rule, operand) => self.compatible(*rule, operand, focus),
            CompatibleCompare(op, a, b) => self.compatible_comparison(*op, a, b, focus),
            ContextItem => Self::context_item(focus),
            Root => self.root(focus),
            Sequence(items) => self.sequence(items, focus),
            Call { function, args } => self.call_expression(function, args, focus),
            Step { .. } | Path { .. } | Set(..) if self.may_read() => self.eval_or_read(ir, focus),
            Filter { base, predicate, key } => self.filter(base, predicate, key.as_ref(), focus),
            Hint(_) => Self::unused_hint(),
            Step { axis, test, predicates, key } => self.step(*axis, test, predicates, key.as_ref(), focus),
            Path { lhs, rhs } => self.path(lhs, rhs, focus),
            SimpleMap { lhs, rhs } => self.simple_map(lhs, rhs, focus),
            Or(a, b) => self.or(a, b, focus),
            And(a, b) => self.and(a, b, focus),
            GeneralCompare(op, a, b) => self.general_comparison(*op, a, b, focus),
            ValueCompare(op, a, b) => self.value_comparison(*op, a, b, focus),
            NodeCompare(op, a, b) => self.node_comparison(*op, a, b, focus),
            Concat(a, b) => self.concat(a, b, focus),
            Range(..) => self.range_expression(ir, focus),
            Arithmetic(op, a, b) => self.arithmetic(*op, a, b, focus),
            Set(op, a, b) => self.set(*op, a, b, focus),
            Unary { negate, operand } => self.unary(*negate, operand, focus),
            If { condition, then_branch, else_branch } => self.conditional(condition, then_branch, else_branch, focus),
            For { slot, input, body, lookup } => self.for_expression(*slot, input, body, lookup.as_deref(), focus),
            Calculation { first, slot, links } => self.calculation(first, *slot, links, focus),
            Let { slot, value, body } => self.let_expression(*slot, value, body, focus),
            Quantified { every, slot, input, body, lookup } => {
                self.quantified(*every, *slot, (input, lookup.as_deref()), body, focus)
            }
            InstanceOf { expr, ty } => self.instance_of(expr, ty, focus),
            TreatAs { expr, ty } => self.treat_as(expr, ty, focus),
            Cast { expr, target, optional } => self.cast_expression(expr, target, *optional, focus),
            Castable { expr, target, optional } => self.castable(expr, target, *optional, focus),
        }
    }

    /// The value of a hint that no index used.
    #[inline(never)]
    fn unused_hint() -> Result<Sequence> {
        Ok(Sequence::from(true))
    }

    #[inline(never)]
    fn root(&self, focus: Option<&Focus>) -> Result<Sequence> {
        let focus = focus.ok_or_else(|| Error::new("XPDY0002", "the context item is absent"))?;
        let node =
            focus.item.as_node().ok_or_else(|| Error::new("XPTY0020", "the context item for '/' is not a node"))?;
        let root = node.root();
        if root.kind() != nimloth_xdm::NodeKind::Document {
            return Err(Error::new(
                "XPDY0050",
                "the root of the tree containing the context node is not a document node",
            ));
        }
        Ok(Sequence::from(root))
    }

    pub(super) fn range_bound(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Option<nimloth_xdm::Integer>> {
        let value = self.eval_operand(ir, focus)?;
        let Some(v) = self.single_atomic(value, "a range expression")? else {
            return Ok(None);
        };
        let v = match v.into_plain() {
            AtomicValue::UntypedAtomic(s) => nimloth_xdm::atomic::cast_from_str(&s, AtomicType::Integer)?,
            other => other,
        };
        match v {
            AtomicValue::Integer(i, _) => Ok(Some(i)),
            other => Err(Error::new(
                "XPTY0004",
                format!("range operands must be xs:integer, got xs:{}", other.atomic_type().local_name()),
            )),
        }
    }

    pub(super) fn cast(&self, value: Sequence, target: &CastTarget, optional: bool) -> Result<Sequence> {
        let v = self.single_atomic(value, "a cast expression")?;
        let Some(v) = v else {
            return if optional {
                Ok(Sequence::empty())
            } else {
                Err(Error::new("XPTY0004", "cannot cast an empty sequence (use '?' to allow it)"))
            };
        };
        let resolve = |prefix: Option<&str>| self.namespace(prefix);
        if let CastTarget::Schema(ty) = target {
            return Ok(ty
                .cast(&v, &ValueContext::new(&resolve, self.env.budget))?
                .into_iter()
                .map(Item::Atomic)
                .collect());
        }
        let v = v.into_plain();
        let target = match target {
            CastTarget::Atomic(t) => *t,
            CastTarget::Schema(t) => return Err(Error::new("XPST0051", format!("cannot cast to {}", t.describe()))),
            // xs:error has no member types: every value fails (FORG0001).
            CastTarget::Error => {
                return Err(Error::new("FORG0001", format!("cannot cast {} to xs:error", v.string_value())));
            }
            // Union cast (§3.14.2): numeric values already belong to a member
            // type; anything else is tried against the members in order,
            // xs:double first, which accepts every numeric lexical form.
            // List types (F&O §19.3.6): the whitespace-separated tokens
            // of a string, each cast to the item type; at least one.
            CastTarget::List(item) => {
                let text = match &v {
                    AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) => s.clone(),
                    other => {
                        return Err(Error::new(
                            "XPTY0004",
                            format!("cannot cast xs:{} to a list type", other.atomic_type().local_name()),
                        ));
                    }
                };
                let tokens: Vec<&str> =
                    text.split(nimloth_xdm::chars::is_xml_whitespace).filter(|t| !t.is_empty()).collect();
                if tokens.is_empty() {
                    return Err(Error::new("FORG0001", "a list value must contain at least one item"));
                }
                return tokens
                    .into_iter()
                    .map(|t| nimloth_xdm::atomic::cast_from_str(t, *item).map(Item::Atomic))
                    .collect::<Result<Vec<_>>>()
                    .map(Sequence::from_vec);
            }
            CastTarget::Numeric => {
                return if v.is_numeric() {
                    Ok(Sequence::from(v))
                } else {
                    Ok(Sequence::from(cast(&v, AtomicType::Double)?))
                };
            }
        };
        self.env.budget.spend(cast_cost(&v, target))?;
        if target == AtomicType::QName {
            if let AtomicValue::String(s, _) | AtomicValue::UntypedAtomic(s) = &v {
                return cast_string_to_qname(s, &resolve).map(Sequence::from);
            }
        }
        Ok(Sequence::from(cast(&v, target)?))
    }
}
