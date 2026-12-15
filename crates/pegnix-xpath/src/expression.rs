//! Compiled expressions and the dynamic context.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use pegnix_functions::EvaluationLimits;
use pegnix_xdm::atomic::DateTime;
use pegnix_xdm::types::SequenceType;
use pegnix_xdm::{CancellationToken, Error, Item, PegnixCode, QName, Result, Sequence, WorkBudget};

use crate::compile::{self, ir::Ir};
use crate::eval::{Environment, Evaluator, Focus};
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
    current_date_time: Option<DateTime>,
    resources: Arc<pegnix_functions::Resources>,
    trace: Option<Arc<TraceHandler>>,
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

    /// Lets `token` cancel evaluations (`pgnx:PGNX0008`).
    pub fn set_cancellation(&mut self, token: Option<CancellationToken>) {
        self.cancellation = token;
    }

    /// Sets the external resources (documents, text resources,
    /// collections, environment variables) available to `fn:doc` and
    /// friends. By default there are none.
    pub fn set_resources(&mut self, resources: Arc<pegnix_functions::Resources>) {
        self.resources = resources;
    }

    /// The external resources.
    pub fn resources(&self) -> &pegnix_functions::Resources {
        &self.resources
    }

    /// Sets what happens with the values given to `fn:trace`. Without a
    /// handler they are ignored.
    pub fn set_trace(&mut self, handler: Option<Arc<TraceHandler>>) {
        self.trace = handler;
    }

    /// Sets the implicit timezone in minutes east of UTC (default 0, UTC).
    /// Must be within ±14 hours.
    pub fn set_implicit_timezone(&mut self, minutes: i16) -> Result<()> {
        if !(-14 * 60..=14 * 60).contains(&minutes) {
            return Err(Error::pegnix(PegnixCode::InvalidArgument, format!("invalid implicit timezone {minutes}")));
        }
        self.implicit_timezone = minutes;
        Ok(())
    }

    /// The implicit timezone in minutes east of UTC.
    pub fn implicit_timezone(&self) -> i16 {
        self.implicit_timezone
    }

    /// Fixes the current date and time (by default the system clock is read
    /// once at the start of each evaluation).
    pub fn set_current_date_time(&mut self, value: Option<DateTime>) {
        self.current_date_time = value;
    }

    /// The current date and time for an evaluation starting now: the fixed
    /// value if set, otherwise the system clock in the implicit timezone.
    fn now(&self) -> Result<DateTime> {
        if let Some(fixed) = &self.current_date_time {
            return Ok(fixed.clone());
        }
        let since_epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        // Millisecond precision, as is common for current-dateTime().
        let millis = i128::try_from(since_epoch.as_millis()).unwrap_or(0);
        let seconds = pegnix_xdm::Decimal::from_parts(millis, 3);
        DateTime::from_unix_seconds(&seconds, self.implicit_timezone)
    }
}

/// A compiled, immutable XPath expression. It can be evaluated any number
/// of times, against different dynamic contexts, from multiple threads.
pub struct CompiledExpression {
    ir: Ir,
    slots: usize,
    externals: Vec<QName>,
    source: Arc<str>,
    namespaces: HashMap<String, String>,
    default_element_namespace: Option<String>,
    base_uri: Option<String>,
    functions: Arc<pegnix_functions::FunctionLibrary>,
    decimal_formats: HashMap<Option<QName>, pegnix_functions::DecimalFormat>,
    collations: HashMap<String, String>,
    default_collation: String,
    collation: Option<pegnix_functions::Collation>,
    schema: Option<Arc<dyn pegnix_xdm::SchemaComponents>>,
    /// The declared type of the context item, which the compiler relied on.
    context_item_type: Option<SequenceType>,
}

impl fmt::Debug for CompiledExpression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledExpression").field("source", &self.source).finish()
    }
}

/// Parses and statically analyzes an expression.
pub fn compile(source: &str, context: &StaticContext) -> Result<CompiledExpression> {
    compile_within(source, context, &context.budget())
}

/// Like [`compile`], with steps from `budget`, which replaces the step limit
/// and the cancellation token of the context.
pub fn compile_within(source: &str, context: &StaticContext, budget: &WorkBudget) -> Result<CompiledExpression> {
    let result = parser::parse(source, context, budget).and_then(|ast| compile::compile(&ast, context, budget));
    let compiled = result.map_err(|e| e.locate(source))?;
    Ok(CompiledExpression {
        ir: compiled.ir,
        slots: compiled.slots,
        externals: compiled.externals,
        source: Arc::from(source),
        namespaces: context.namespaces().clone(),
        default_element_namespace: context.default_element_namespace().map(str::to_owned),
        base_uri: context.base_uri().map(str::to_owned),
        functions: context.functions().clone(),
        decimal_formats: context.decimal_formats().clone(),
        collations: context.collations().clone(),
        default_collation: context.default_collation().to_owned(),
        collation: context.default_collation_object(),
        schema: context.schema().cloned(),
        context_item_type: context.context_item_type().cloned().map(SequenceType::one),
    })
}

impl CompiledExpression {
    /// The source text.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The external variables the expression references.
    pub fn external_variables(&self) -> &[QName] {
        &self.externals
    }

    /// A textual rendering of the compiled expression tree.
    pub fn explain(&self) -> String {
        compile::explain(&self.ir)
    }

    /// Evaluates the expression.
    pub fn evaluate(&self, context: &DynamicContext) -> Result<Sequence> {
        let budget = WorkBudget::new(context.limits.max_steps).with_cancellation(context.cancellation.clone());
        self.evaluate_within(context, &budget)
    }

    /// Evaluates the expression with steps from `budget`, which can be
    /// shared by several evaluations. It replaces the step limit and the
    /// cancellation token of the context.
    pub fn evaluate_within(&self, context: &DynamicContext, budget: &WorkBudget) -> Result<Sequence> {
        if let (Some(item), Some(expected)) = (&context.context_item, &self.context_item_type) {
            if !expected.matches_within(&Sequence::one(item.clone()), budget)? {
                return Err(Error::new("XPTY0004", format!("the context item is not of the declared type {expected}")));
            }
        }
        let mut externals = Vec::with_capacity(self.externals.len());
        for name in &self.externals {
            match context.variables.get(name) {
                Some(v) => externals.push(v.clone()),
                None => {
                    return Err(Error::new(
                        "XPDY0002",
                        format!("no value supplied for external variable ${}", name.readable()),
                    ));
                }
            }
        }
        let now = context.now()?;
        let env = Environment {
            externals: &externals,
            limits: &context.limits,
            budget,
            namespaces: &self.namespaces,
            default_element_namespace: self.default_element_namespace.as_deref(),
            base_uri: self.base_uri.as_deref(),
            implicit_timezone: context.implicit_timezone,
            current_date_time: &now,
            schema: self.schema.as_ref(),
            functions: &self.functions,
            decimal_formats: &self.decimal_formats,
            default_collation: &self.default_collation,
            collation: self.collation.as_ref(),
            collations: &self.collations,
            resources: Some(&context.resources),
            trace: context.trace.as_deref(),
            documents: std::cell::RefCell::new(HashMap::new()),
        };
        let focus = context.context_item.clone().map(|item| Focus { item, position: 1, size: 1 });
        Evaluator::new(&env, self.slots).eval(&self.ir, focus.as_ref()).map_err(|e| e.locate(&self.source))
    }
}
