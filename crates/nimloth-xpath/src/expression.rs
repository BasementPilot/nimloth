//! Compiled expressions and the dynamic context.

use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use nimloth_functions::{
    Clock, EvaluationLimits, FunctionContext, FunctionHost, FunctionSignature, SharedFunctionHost,
};
use nimloth_xdm::atomic::DateTime;
use nimloth_xdm::stack::StackGuard;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{CancellationToken, Error, Item, NimlothCode, Node, Origin, QName, Result, Sequence, WorkBudget};

use crate::ast::Expr;
use crate::compile::Scope;
use crate::compile::{
    self,
    ir::{Ir, SourceText},
};
use crate::eval::joint::Joining;
use crate::eval::parts::{PartSink, Receiver};
use crate::eval::reading::PathReader;
use crate::eval::short;
use crate::eval::{Documents, Environment, Evaluator, Focus, Host, StaticPart};
use crate::parser;
use crate::static_context::StaticContext;

/// Receives the values and the labels given to `fn:trace`.
pub type TraceHandler = dyn Fn(&Sequence, Option<&str>) + Send + Sync;

/// The dynamic context for one evaluation (XPath 3.1 §2.1.2).
#[derive(Clone, Default)]
pub struct DynamicContext {
    context_item: Option<Item>,
    variables: HashMap<QName, Sequence>,
    limits: EvaluationLimits,
    cancellation: Option<CancellationToken>,
    implicit_timezone: i16,
    clock: Option<Clock>,
    resources: Arc<nimloth_functions::Resources>,
    trace: Option<Arc<TraceHandler>>,
    functions: Option<SharedFunctionHost>,
}

impl std::fmt::Debug for DynamicContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DynamicContext")
            .field("context_item", &self.context_item)
            .field("variables", &self.variables)
            .field("limits", &self.limits)
            .field("implicit_timezone", &self.implicit_timezone)
            .field("clock", &self.clock)
            .field("resources", &self.resources)
            .finish_non_exhaustive()
    }
}

impl DynamicContext {
    /// An empty dynamic context: no context item, no variables.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the context item (position and size are 1).
    pub fn set_context_item(&mut self, item: Option<Item>) {
        self.context_item = item;
    }

    /// The context item.
    pub fn context_item(&self) -> Option<&Item> {
        self.context_item.as_ref()
    }

    /// The context for a program that an expression starts: the limits, the
    /// time and the resources are those of the expression. The values of
    /// `fn:trace` go to `traces`.
    ///
    /// # Errors
    ///
    /// None for the contexts that Nimloth has.
    pub fn of_call(context: &dyn FunctionContext, traces: &Traces) -> Result<Self> {
        let budget = context.budget();
        let mut new = Self::new();
        new.set_limits(context.limits().clone().max_steps(budget.remaining()));
        new.set_cancellation(budget.cancellation().cloned());
        new.set_resources(Arc::new(context.resources().cloned().unwrap_or_default()));
        new.set_clock(Some(context.clock().clone()));
        new.set_implicit_timezone(context.implicit_timezone())?;
        new.set_trace(Some(traces.handler()));
        new.set_functions(context.shared_function_host().cloned());
        Ok(new)
    }

    /// Binds an external variable.
    pub fn set_variable(&mut self, name: QName, value: Sequence) {
        self.variables.insert(name, value);
    }

    /// Replaces the evaluation limits.
    pub fn set_limits(&mut self, limits: EvaluationLimits) {
        self.limits = limits;
    }

    /// The evaluation limits.
    pub fn limits(&self) -> &EvaluationLimits {
        &self.limits
    }

    /// Lets `token` cancel evaluations (`nmlt:NMLT0008`).
    pub fn set_cancellation(&mut self, token: Option<CancellationToken>) {
        self.cancellation = token;
    }

    /// Sets the external resources (documents, text resources,
    /// collections, environment variables) available to `fn:doc` and
    /// friends. By default there are none.
    pub fn set_resources(&mut self, resources: Arc<nimloth_functions::Resources>) {
        self.resources = resources;
    }

    /// The external resources.
    pub fn resources(&self) -> &nimloth_functions::Resources {
        &self.resources
    }

    /// Sets what happens with the values given to `fn:trace`. Without a
    /// handler they are ignored.
    pub fn set_trace(&mut self, handler: Option<Arc<TraceHandler>>) {
        self.trace = handler;
    }

    /// Sets what answers the calls of
    /// [declared](nimloth_functions::FunctionDefinition::declaration) functions.
    pub fn set_functions(&mut self, host: Option<SharedFunctionHost>) {
        self.functions = host;
    }

    /// Sets the implicit timezone in minutes east of UTC (default 0, UTC).
    /// Must be within ±14 hours.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` for more than 14 hours.
    pub fn set_implicit_timezone(&mut self, minutes: i16) -> Result<()> {
        if !(-14 * 60..=14 * 60).contains(&minutes) {
            return Err(Error::nimloth(NimlothCode::InvalidArgument, format!("invalid implicit timezone {minutes}")));
        }
        self.implicit_timezone = minutes;
        Ok(())
    }

    /// The implicit timezone in minutes east of UTC.
    pub fn implicit_timezone(&self) -> i16 {
        self.implicit_timezone
    }

    /// Fixes the current date and time. By default the system clock is read once
    /// for each evaluation, if something needs the time. A value without a timezone gets the implicit one.
    pub fn set_current_date_time(&mut self, value: Option<DateTime>) {
        self.clock = value.map(Clock::fixed);
    }

    /// Replaces the clock; `None` is the system clock.
    pub fn set_clock(&mut self, clock: Option<Clock>) {
        self.clock = clock;
    }

    /// The clock for an evaluation that starts now.
    fn start_clock(&self) -> Clock {
        let clock = self.clock.clone().unwrap_or_else(|| Clock::system(self.implicit_timezone));
        clock.in_timezone(self.implicit_timezone)
    }
}

/// A compiled, immutable XPath expression. It can be evaluated any number
/// of times, against different dynamic contexts, from multiple threads.
pub struct CompiledExpression {
    ir: Ir,
    slots: usize,
    externals: Vec<QName>,
    source: Arc<SourceText>,
    stat: Arc<StaticPart>,
    /// The declared type of the context item, which the compiler relied on.
    context_item_type: Option<SequenceType>,
    /// Whether it may be evaluated without an evaluator.
    is_short: bool,
}

impl fmt::Debug for CompiledExpression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledExpression").field("source", &self.source.text).finish()
    }
}

/// Parses and statically analyzes an expression.
///
/// # Errors
///
/// A static error (`XPST0003` for wrong syntax, `XPST0008` for a name that is not declared,
/// `XPST0017` for an unknown function and others) or a type error (`XPTY0004`), with its place in
/// the source.
pub fn compile(source: &str, context: &StaticContext) -> Result<CompiledExpression> {
    compile_within(source, context, &context.budget())
}

/// Like [`compile`], with steps from `budget`, which replaces the step limit
/// and the cancellation token of the context.
///
/// # Errors
///
/// Those of [`compile`]; `err:XPDY0130` if the budget has no steps left, `nmlt:NMLT0008` if it was
/// cancelled.
pub fn compile_within(source: &str, context: &StaticContext, budget: &WorkBudget) -> Result<CompiledExpression> {
    PreparedContext::new(context.clone()).compile(source, budget, &|_| false)
}

/// The functions that an expression names, in the order of the source: as it is
/// written, before anything is evaluated or rewritten.
///
/// # Errors
///
/// Those of the syntax; `nmlt:NMLT0002` for expressions of XQuery.
pub fn function_uses(source: &str, context: &StaticContext) -> Result<Vec<crate::FunctionUse>> {
    let ast = parser::parse(source, context, &context.budget()).map_err(|e| e.locate(source))?;
    crate::uses::function_uses(&ast)
}

/// A static context that many expressions share.
#[derive(Clone, Debug)]
pub struct PreparedContext {
    context: StaticContext,
    stat: Arc<StaticPart>,
}

impl PreparedContext {
    /// Prepares a context for compiling.
    pub fn new(context: StaticContext) -> Self {
        let stat = Arc::new(StaticPart::new(&context));
        Self { context, stat }
    }

    /// The static context.
    pub fn context(&self) -> &StaticContext {
        &self.context
    }

    /// Compiles an expression. Besides the variables of the context, it can
    /// refer to those for which `scope` is true.
    ///
    /// # Errors
    ///
    /// Static errors and type errors.
    pub fn compile(
        &self,
        source: &str,
        budget: &WorkBudget,
        scope: &dyn Fn(&QName) -> bool,
    ) -> Result<CompiledExpression> {
        let ast = parser::parse(source, &self.context, budget).map_err(|e| e.locate(source))?;
        self.compile_ast(&ast, source, budget, scope)
    }

    /// A function of the context as an item.
    pub fn function_item(&self, name: &QName, arity: usize) -> Option<Item> {
        Evaluator::named_function(&self.stat, name, arity)
    }

    /// Parses an expression without compiling it.
    ///
    /// # Errors
    ///
    /// Syntax errors, and names with undeclared prefixes.
    pub fn parse(&self, source: &str, budget: &WorkBudget) -> Result<Expr> {
        parser::parse(source, &self.context, budget).map_err(|e| e.locate(source))
    }

    /// Parses a sequence type such as `xs:integer*`.
    ///
    /// # Errors
    ///
    /// Syntax errors and unknown types.
    pub fn parse_sequence_type(&self, source: &str) -> Result<SequenceType> {
        parser::parse_sequence_type(source, &self.context)
    }

    /// The signature of a function that the caller adds, with types as in
    /// expressions.
    ///
    /// # Errors
    ///
    /// `nmlt:NMLT0005` if the name has no namespace, and those of
    /// [`parse_sequence_type`](Self::parse_sequence_type).
    pub fn signature(&self, name: QName, parameters: &[&str], result: &str) -> Result<FunctionSignature> {
        if name.namespace().is_none() {
            let message = format!("the function '{}' needs a namespace", name.local_name());
            return Err(Error::nimloth(NimlothCode::InvalidArgument, message));
        }
        let parameters = parameters.iter().map(|ty| self.parse_sequence_type(ty)).collect::<Result<_>>()?;
        Ok(FunctionSignature::new(name, parameters, self.parse_sequence_type(result)?))
    }

    /// Compiles a part of an expression that was parsed with this context.
    ///
    /// # Errors
    ///
    /// Static errors and type errors.
    pub fn compile_ast(
        &self,
        ast: &Expr,
        source: &str,
        budget: &WorkBudget,
        scope: &dyn Fn(&QName) -> bool,
    ) -> Result<CompiledExpression> {
        finish(ast, source, self, budget, scope)
    }

    /// The same for one of many parts of a text, which all share it.
    ///
    /// # Errors
    ///
    /// Static errors and type errors.
    pub fn compile_part(
        &self,
        ast: &Expr,
        source: &Arc<str>,
        budget: &WorkBudget,
        scope: &dyn Fn(&QName) -> bool,
    ) -> Result<CompiledExpression> {
        finish(ast, Arc::clone(source), self, budget, scope)
    }
}

fn finish(
    ast: &Expr,
    source: impl Into<Arc<str>>,
    prepared: &PreparedContext,
    budget: &WorkBudget,
    scope: &Scope<'_>,
) -> Result<CompiledExpression> {
    let context = &prepared.context;
    let source = Arc::new(SourceText { text: source.into(), origin: OnceLock::new() });
    let result = compile::compile(ast, context, &prepared.stat, &source, budget, scope);
    let compiled = result.map_err(|e| match &prepared.stat.module {
        Some(_) => prepared.stat.locate(e),
        None => e.locate(&source.text),
    })?;
    Ok(CompiledExpression {
        is_short: short::is_short(&compiled.ir),
        ir: compiled.ir,
        slots: compiled.slots,
        externals: compiled.externals,
        source,
        stat: Arc::clone(&prepared.stat),
        context_item_type: context.context_item_type().cloned().map(SequenceType::one),
    })
}

/// The values of external variables, by index.
type Variables<'v> = dyn Fn(usize) -> Result<Sequence> + 'v;

/// What [`CompiledExpression::evaluate_until_call`] yields.
#[derive(Debug)]
pub enum Evaluated {
    /// The value.
    Value(Sequence),
    /// The value is that of a call: the number of the function and the
    /// converted arguments.
    Call(usize, Vec<Sequence>),
}

impl CompiledExpression {
    pub(crate) fn ir(&self) -> &Ir {
        &self.ir
    }

    pub(crate) fn has_collation(&self) -> bool {
        self.stat.collation.is_some()
    }

    /// The source text.
    pub fn source(&self) -> &str {
        &self.source.text
    }

    /// The same to be kept without a copy.
    pub fn shared_source(&self) -> Arc<str> {
        Arc::clone(&self.source.text)
    }

    /// Says where the expression is in a program. Its errors then have this place, also those of functions
    /// that are called elsewhere.
    pub fn set_origin(&self, origin: Arc<Origin>) {
        // The first one stays.
        let _ = self.source.origin.set(origin);
    }

    /// What [`CompiledExpression::set_origin`] has said.
    pub fn origin(&self) -> Option<&Arc<Origin>> {
        self.source.origin.get()
    }

    /// The external variables the expression references.
    pub fn external_variables(&self) -> &[QName] {
        &self.externals
    }

    /// A textual rendering of the compiled expression tree.
    pub fn explain(&self) -> String {
        compile::explain(&self.ir)
    }

    /// The type that every value of the expression has, as far as it is known
    /// without evaluating it.
    pub fn static_type(&self) -> SequenceType {
        self.ir.ty.to_sequence_type()
    }

    /// The default budget of an evaluation.
    pub fn budget(context: &DynamicContext) -> WorkBudget {
        WorkBudget::new(context.limits.max_steps).with_cancellation(context.cancellation.clone())
    }

    /// Evaluates the expression.
    ///
    /// # Errors
    ///
    /// A type error or dynamic error of the expression (such as `FOAR0001` for a division by zero),
    /// or `err:XPDY0130` if a limit is exceeded.
    pub fn evaluate(&self, context: &DynamicContext) -> Result<Sequence> {
        self.evaluate_within(context, &Self::budget(context))
    }

    /// Evaluates the expression with steps from `budget`, which can be
    /// shared by several evaluations. It replaces the step limit and the
    /// cancellation token of the context.
    ///
    /// # Errors
    ///
    /// Those of [`CompiledExpression::evaluate`]; `err:XPDY0130` if the budget has no steps left,
    /// `nmlt:NMLT0008` if it was cancelled.
    pub fn evaluate_within(&self, context: &DynamicContext, budget: &WorkBudget) -> Result<Sequence> {
        self.evaluate_answered(context, budget, None)
    }

    /// Like [`evaluate_within`](Self::evaluate_within), with `functions` for the
    /// calls of [declared](nimloth_functions::FunctionDefinition::declaration) functions.
    ///
    /// # Errors
    ///
    /// Those of [`evaluate_within`](Self::evaluate_within) and of `functions`.
    pub fn evaluate_answered(
        &self,
        context: &DynamicContext,
        budget: &WorkBudget,
        functions: Option<&dyn FunctionHost>,
    ) -> Result<Sequence> {
        if let (Some(item), Some(expected)) = (&context.context_item, &self.context_item_type) {
            if !expected.matches_within(&Sequence::one(item.clone()), budget)? {
                return Err(Error::new("XPTY0004", format!("the context item is not of the declared type {expected}")));
            }
        }
        let mut externals = Vec::with_capacity(self.externals.len());
        for name in &self.externals {
            match context.variables.get(name) {
                Some(v) => externals.push(v.clone().detached()),
                None => {
                    return Err(Error::new(
                        "XPDY0002",
                        format!("no value supplied for external variable ${}", name.readable()),
                    ));
                }
            }
        }
        let clock = context.start_clock();
        let env = Environment {
            externals: &|index| Ok(externals.get(index).cloned().unwrap_or_default()),
            limits: &context.limits,
            budget,
            implicit_timezone: context.implicit_timezone,
            clock: &clock,
            functions,
            shared_functions: context.functions.as_ref(),
            resources: Some(&context.resources),
            trace: context.trace.as_deref(),
            documents: &Documents::default(),
            host: None,
        };
        let item = context.context_item.clone().map(Item::detached);
        let focus = item.clone().map(|item| Focus { item, position: 1, size: 1 });
        let guard = StackGuard::new(env.limits.max_stack_bytes);
        let mut evaluator = Evaluator::new(&env, Arc::clone(&self.stat), self.slots, guard);
        evaluator.initial = item;
        evaluator.eval(&self.ir, focus.as_ref()).map_err(|e| self.locate(e))
    }

    /// Evaluates the expression as part of a program of another language.
    /// `variables` gives the values of the [external
    /// variables](CompiledExpression::external_variables) by index, and
    /// `initial` the item for functions such as `fn:current` of XSLT.
    ///
    /// # Errors
    ///
    /// Type errors and dynamic errors.
    pub fn evaluate_hosted(
        &self,
        program: &ProgramContext,
        host: &Rc<dyn Host>,
        focus: Option<&Focus>,
        initial: Option<&Item>,
        variables: &dyn Fn(usize) -> Result<Sequence>,
    ) -> Result<Sequence> {
        self.evaluate_joined(program, host, focus, initial, variables, Joining::alone())
    }

    /// The same for something that shares the content of a streamed document with
    /// others.
    ///
    /// # Errors
    ///
    /// Type errors and dynamic errors.
    pub fn evaluate_joined(
        &self,
        program: &ProgramContext,
        host: &Rc<dyn Host>,
        focus: Option<&Focus>,
        initial: Option<&Item>,
        variables: &dyn Fn(usize) -> Result<Sequence>,
        join: Joining<'_>,
    ) -> Result<Sequence> {
        match self.evaluate_in(program, host, focus, initial, variables, (false, join))? {
            Evaluated::Value(value) => Ok(value),
            Evaluated::Call(..) => Err(Error::new("XPST0003", "internal error: a call was not expected")),
        }
    }

    /// Like [`evaluate_hosted`](CompiledExpression::evaluate_hosted) for small expressions whose value
    /// does not depend on the program, and without a streamed document. `None` means that this one
    /// needs the other way.
    ///
    /// # Errors
    ///
    /// Type errors and dynamic errors.
    pub fn evaluate_short(
        &self,
        program: &ProgramContext,
        focus: Option<&Focus>,
        variables: &dyn Fn(usize) -> Result<Sequence>,
    ) -> Result<Option<Sequence>> {
        if !self.is_short || program.limits.max_depth < short::MAX_DEPTH {
            return Ok(None);
        }
        let short = short::Short {
            externals: variables,
            budget: &program.budget,
            max_length: program.limits.max_sequence_length,
            implicit_timezone: program.implicit_timezone,
            focus,
        };
        short.eval(&self.ir).map_err(|e| self.locate(e))
    }

    /// Whether [`evaluate_condition`](CompiledExpression::evaluate_condition) can take less time than
    /// the evaluation, because the first node is enough.
    #[must_use]
    pub fn asks_for_nodes(&self) -> bool {
        !self.is_short
            && matches!(self.ir.kind, crate::compile::ir::IrKind::Step { .. } | crate::compile::ir::IrKind::Path { .. })
    }

    /// Like [`evaluate_joined`](CompiledExpression::evaluate_joined) for conditions: the value is one that
    /// has the same effective boolean value.
    ///
    /// # Errors
    ///
    /// Type errors and dynamic errors.
    pub fn evaluate_condition(
        &self,
        program: &ProgramContext,
        host: &Rc<dyn Host>,
        focus: Option<&Focus>,
        initial: Option<&Item>,
        variables: &dyn Fn(usize) -> Result<Sequence>,
        mut join: Joining<'_>,
    ) -> Result<Sequence> {
        let env = program.environment(host, variables);
        let mut evaluator = Evaluator::new(&env, Arc::clone(&self.stat), self.slots, program.guard);
        evaluator.join = join.lend();
        evaluator.initial = initial.cloned();
        let result = match evaluator.nonempty_path(&self.ir, focus) {
            Ok(Some(nonempty)) => Ok(Sequence::from(nonempty)),
            Ok(None) => evaluator.eval(&self.ir, focus),
            Err(error) => Err(error),
        };
        result.map_err(|e| self.locate(e))
    }

    /// Like [`evaluate_hosted`](CompiledExpression::evaluate_hosted). With
    /// `leave_call`, a call of a [numbered](nimloth_functions::FunctionDefinition::numbered)
    /// function whose result would be that of the expression is left to the
    /// caller, so that recursion of this kind takes no stack.
    ///
    /// # Errors
    ///
    /// Type errors and dynamic errors.
    pub fn evaluate_until_call(
        &self,
        program: &ProgramContext,
        host: &Rc<dyn Host>,
        focus: Option<&Focus>,
        initial: Option<&Item>,
        variables: &dyn Fn(usize) -> Result<Sequence>,
        leave_call: bool,
    ) -> Result<Evaluated> {
        self.evaluate_in(program, host, focus, initial, variables, (leave_call, Joining::alone()))
    }

    fn evaluate_in(
        &self,
        program: &ProgramContext,
        host: &Rc<dyn Host>,
        focus: Option<&Focus>,
        initial: Option<&Item>,
        variables: &dyn Fn(usize) -> Result<Sequence>,
        (leave_call, mut join): (bool, Joining<'_>),
    ) -> Result<Evaluated> {
        let env = program.environment(host, variables);
        let mut evaluator = Evaluator::new(&env, Arc::clone(&self.stat), self.slots, program.guard);
        evaluator.join = join.lend();
        evaluator.initial = initial.cloned();
        let result = match leave_call {
            true => evaluator.eval_until_call(&self.ir, focus),
            false => evaluator.eval(&self.ir, focus).map(Evaluated::Value),
        };
        result.map_err(|e| self.locate(e))
    }

    /// Like [`evaluate_hosted`](CompiledExpression::evaluate_hosted), but passes
    /// the items one by one to `visit`, until that returns true. Where the
    /// expression goes through a streamed document, nothing else of it is in
    /// memory then, and `visit` gets `true` with the item: nobody knows how many
    /// there will be. `join` is the content that the expression shares with others,
    /// and `visit` gets the same for that of the item. Returns whether `visit` ended
    /// it.
    ///
    /// # Errors
    ///
    /// Type errors, dynamic errors, and those of `visit`.
    pub fn visit_hosted(
        &self,
        program: &ProgramContext,
        host: &Rc<dyn Host>,
        focus: Option<&Focus>,
        initial: Option<&Item>,
        (variables, mut join): (&Variables<'_>, Joining<'_>),
        visit: &mut dyn FnMut(Item, bool, Joining<'_>) -> Result<bool>,
    ) -> Result<bool> {
        let env = program.environment(host, variables);
        let mut evaluator = Evaluator::new(&env, Arc::clone(&self.stat), self.slots, program.guard);
        evaluator.join = join.lend();
        evaluator.initial = initial.cloned();
        // Errors of `visit` are not those of this expression.
        let mut outer = None;
        let result =
            evaluator.visit_joined(&self.ir, focus, &mut |ev, item, join| match visit(item, ev.passing, join) {
                Ok(stop) => Ok(stop),
                Err(e) => {
                    // Others that share the content have to know that this is not just the end.
                    outer = Some(e.clone());
                    Err(e)
                }
            });
        match outer {
            Some(e) => Err(e),
            None => result.map_err(|e| self.locate(e)),
        }
    }

    /// Evaluates the expression and passes on its value in parts, as they come.
    ///
    /// # Errors
    ///
    /// Type errors and dynamic errors, and those of `sink`.
    pub fn pass_on_hosted(
        &self,
        program: &ProgramContext,
        host: &Rc<dyn Host>,
        focus: Option<&Focus>,
        initial: Option<&Item>,
        (variables, mut join): (&Variables<'_>, Joining<'_>),
        sink: &mut dyn PartSink,
    ) -> Result<()> {
        let env = program.environment(host, variables);
        let mut evaluator = Evaluator::new(&env, Arc::clone(&self.stat), self.slots, program.guard);
        evaluator.join = join.lend();
        evaluator.initial = initial.cloned();
        let mut receiver = Receiver { sink, error: None };
        let result = evaluator.pass_on(&self.ir, focus, &mut receiver);
        match receiver.error {
            Some(error) => Err(error),
            None => result.map_err(|e| self.locate(e)),
        }
    }

    /// The nodes that the expression selects in a document that is being read,
    /// one by one with [`read_node`](Self::read_node). `None` if it is not made
    /// of steps down from a node whose content is still to be read.
    ///
    /// # Errors
    ///
    /// Type errors and dynamic errors.
    pub fn path_reader(
        &self,
        program: &ProgramContext,
        host: &Rc<dyn Host>,
        focus: Option<&Focus>,
        variables: &dyn Fn(usize) -> Result<Sequence>,
    ) -> Result<Option<PathReader<'_>>> {
        let env = program.environment(host, variables);
        let mut evaluator = Evaluator::new(&env, Arc::clone(&self.stat), self.slots, program.guard);
        PathReader::new(&mut evaluator, &self.ir, focus).map_err(|e| self.locate(e))
    }

    /// The next node of a [`PathReader`] of this expression. The one before must
    /// not be used any more, or its content is read into memory.
    ///
    /// # Errors
    ///
    /// Type errors, dynamic errors and those of the document.
    pub fn read_node(
        &self,
        reader: &mut PathReader<'_>,
        program: &ProgramContext,
        host: &Rc<dyn Host>,
        variables: &dyn Fn(usize) -> Result<Sequence>,
    ) -> Result<Option<Node>> {
        let env = program.environment(host, variables);
        let mut evaluator = Evaluator::new(&env, Arc::clone(&self.stat), self.slots, program.guard);
        reader.next(&mut evaluator).map_err(|e| self.locate(e))
    }

    /// Whether the expression may depend on the size of its focus.
    pub fn reads_size(&self) -> bool {
        compile::infer::reads_size(&self.ir) || compile::infer::may_refer_to_size(&self.ir)
    }

    fn locate(&self, error: Error) -> Error {
        match &self.stat.module {
            Some(_) => self.stat.locate(error),
            None => self.source.locate(error),
        }
    }

    /// Whether, as a predicate, it selects items regardless of their
    /// position: it is never a number, and does not call `fn:position` or
    /// `fn:last`.
    pub fn ignores_position(&self) -> bool {
        compile::infer::position_independent(&self.ir)
    }

    /// Whether the expression calls a function with this name, not counting
    /// the bodies of inline functions.
    pub fn calls(&self, namespace: Option<&str>, local: &str) -> bool {
        let mut open = vec![&self.ir];
        while let Some(ir) = open.pop() {
            if matches!(&ir.kind, compile::ir::IrKind::Call { function, .. } if function.name().is(namespace, local)) {
                return true;
            }
            open.extend(ir.children());
        }
        false
    }

    /// The value, if the expression is a constant.
    pub fn constant(&self) -> Option<&Sequence> {
        self.ir.as_const()
    }
}

/// Values and labels of `fn:trace` in a program that runs on a thread of its
/// own, for the handler of the expression that started it.
#[derive(Clone, Default, Debug)]
pub struct Traces(Arc<std::sync::Mutex<Vec<Trace>>>);

type Trace = (Sequence, Option<String>);

impl Traces {
    /// No values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a value.
    pub fn push(&self, value: Sequence, label: Option<&str>) {
        if let Ok(mut traces) = self.0.lock() {
            traces.push((value, label.map(str::to_owned)));
        }
    }

    /// A handler that adds the values.
    pub fn handler(&self) -> Arc<TraceHandler> {
        let traces = self.clone();
        Arc::new(move |value: &Sequence, label: Option<&str>| traces.push(value.clone(), label))
    }

    /// Passes the values on.
    pub fn pass_on(&self, context: &mut dyn FunctionContext) {
        let traces = self.0.lock().map(|mut t| std::mem::take(&mut *t)).unwrap_or_default();
        for (value, label) in traces {
            context.trace(&value, label.as_deref());
        }
    }
}

/// What the expressions of one run of a program have in common.
pub struct ProgramContext {
    /// Limits for each expression.
    pub limits: EvaluationLimits,
    /// Where all work takes its steps from.
    pub budget: WorkBudget,
    /// Measures the stack from the start of the program.
    pub guard: StackGuard,
    /// Minutes east of UTC.
    pub implicit_timezone: i16,
    /// The current date and time.
    pub clock: Clock,
    /// External resources.
    pub resources: Arc<nimloth_functions::Resources>,
    /// Receives the output of `fn:trace`.
    pub trace: Option<Arc<TraceHandler>>,
    /// Answers the calls of functions that were only declared.
    pub functions: Option<SharedFunctionHost>,
    /// The documents loaded so far.
    pub documents: Documents,
}

impl std::fmt::Debug for ProgramContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProgramContext")
            .field("limits", &self.limits)
            .field("implicit_timezone", &self.implicit_timezone)
            .field("clock", &self.clock)
            .finish_non_exhaustive()
    }
}

impl ProgramContext {
    fn environment<'a>(&'a self, host: &'a Rc<dyn Host>, externals: &'a crate::eval::Externals<'a>) -> Environment<'a> {
        Environment {
            externals,
            limits: &self.limits,
            budget: &self.budget,
            implicit_timezone: self.implicit_timezone,
            clock: &self.clock,
            functions: None,
            shared_functions: self.functions.as_ref(),
            resources: Some(&self.resources),
            trace: self.trace.as_deref(),
            documents: &self.documents,
            host: Some(host),
        }
    }

    /// Calls a function item.
    ///
    /// # Errors
    ///
    /// Those of the function.
    pub fn call(&self, host: &Rc<dyn Host>, function: &Item, args: Vec<Sequence>) -> Result<Sequence> {
        let env = self.environment(host, &|_| Ok(Sequence::empty()));
        let mut evaluator = Evaluator::new(&env, Arc::new(StaticPart::new(&StaticContext::new())), 0, self.guard);
        evaluator.call_item(function, args)
    }

    /// The common part of a dynamic context, for a run that starts now.
    ///
    /// # Errors
    ///
    /// If the current time is out of range.
    pub fn new(context: &DynamicContext) -> Result<Self> {
        Ok(Self {
            limits: context.limits.clone(),
            budget: WorkBudget::new(context.limits.max_steps).with_cancellation(context.cancellation.clone()),
            guard: StackGuard::new(context.limits.max_stack_bytes),
            implicit_timezone: context.implicit_timezone,
            clock: context.start_clock(),
            resources: Arc::clone(&context.resources),
            trace: context.trace.clone(),
            functions: context.functions.clone(),
            documents: Documents::default(),
        })
    }
}
