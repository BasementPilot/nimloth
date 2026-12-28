//! The dynamic context as seen by functions.

use nimloth_xdm::{Error, Item, Result, Sequence, WorkBudget};

/// Configurable limits that protect against runaway evaluation.
///
/// Exceeding a limit raises `err:XPDY0130`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluationLimits {
    /// Maximum nesting depth of expression evaluation.
    pub max_depth: usize,
    /// Maximum number of items in a materialized sequence: 50,000,000 by
    /// default, 10,000,000 where addresses have 32 bits.
    pub max_sequence_length: usize,
    /// Maximum length (in bytes) of a constructed string: 1 GiB by default,
    /// 256 MiB where addresses have 32 bits. Constant parts of an expression
    /// are computed when it is compiled, with a limit of 1 MiB instead of this
    /// one, and the texts of single values such as numbers do not count.
    pub max_string_length: usize,
    /// Maximum stack growth (in bytes) allowed for evaluating one
    /// expression; deeper recursion raises `err:XPDY0130`.
    pub max_stack_bytes: usize,
    /// Maximum number of steps of one evaluation (see [`WorkBudget`]).
    /// Unlimited (`u64::MAX`) by default; set it for untrusted expressions.
    pub max_steps: u64,
}

/// Whether addresses have 32 bits. A buffer must be shorter than 2 GiB then,
/// also when it doubles to grow, or the program would end.
const SMALL_MEMORY: bool = usize::BITS <= 32;

impl Default for EvaluationLimits {
    fn default() -> Self {
        Self {
            max_depth: 512,
            max_sequence_length: if SMALL_MEMORY { 10_000_000 } else { 50_000_000 },
            max_string_length: if SMALL_MEMORY { 1 << 28 } else { 1 << 30 },
            max_stack_bytes: nimloth_xdm::stack::DEFAULT_STACK_BUDGET,
            max_steps: u64::MAX,
        }
    }
}

/// The methods that are called like an option set it and leave the others unchanged.
impl EvaluationLimits {
    /// Sets [`max_depth`](Self#structfield.max_depth).
    #[must_use]
    pub fn max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    /// Sets [`max_sequence_length`](Self#structfield.max_sequence_length).
    #[must_use]
    pub fn max_sequence_length(mut self, max_sequence_length: usize) -> Self {
        self.max_sequence_length = max_sequence_length;
        self
    }

    /// Sets [`max_string_length`](Self#structfield.max_string_length).
    #[must_use]
    pub fn max_string_length(mut self, max_string_length: usize) -> Self {
        self.max_string_length = max_string_length;
        self
    }

    /// Sets [`max_stack_bytes`](Self#structfield.max_stack_bytes).
    #[must_use]
    pub fn max_stack_bytes(mut self, max_stack_bytes: usize) -> Self {
        self.max_stack_bytes = max_stack_bytes;
        self
    }

    /// Sets [`max_steps`](Self#structfield.max_steps).
    #[must_use]
    pub fn max_steps(mut self, max_steps: u64) -> Self {
        self.max_steps = max_steps;
        self
    }

    /// Checks a sequence length against the limit.
    pub fn check_sequence_length(&self, len: usize) -> Result<()> {
        if len > self.max_sequence_length {
            return Err(Error::dynamic_limit(format!(
                "sequence of {len} items exceeds the limit of {} items",
                self.max_sequence_length
            )));
        }
        Ok(())
    }

    /// Checks a string length against the limit.
    pub fn check_string_length(&self, len: usize) -> Result<()> {
        if len > self.max_string_length {
            return Err(Error::dynamic_limit(format!(
                "string of {len} bytes exceeds the limit of {} bytes",
                self.max_string_length
            )));
        }
        Ok(())
    }
}

/// The parts of the dynamic context available to function implementations.
///
/// Implemented by each language's evaluator.
pub trait FunctionContext {
    /// The context item, if the focus is defined.
    fn context_item(&self) -> Option<&Item>;
    /// The context position (1-based), if the focus is defined.
    fn context_position(&self) -> Option<usize>;
    /// The context size, if the focus is defined.
    fn context_size(&self) -> Option<usize>;
    /// Evaluation limits.
    fn limits(&self) -> &EvaluationLimits;
    /// Where functions take the steps for their work from. Every call takes
    /// steps for the size of its arguments and of its result; functions
    /// whose work is not proportional to these take more themselves.
    fn budget(&self) -> &WorkBudget;
    /// The URI of the default collation.
    fn default_collation(&self) -> &str;
    /// The static base URI.
    fn static_base_uri(&self) -> Option<&str>;
    /// The version of XML whose characters strings can have.
    fn xml_version(&self) -> nimloth_xdm::XmlVersion {
        nimloth_xdm::XmlVersion::V1_0
    }
    /// The place of a node among the siblings of its kind and name, counted from 1.
    ///
    /// # Errors
    ///
    /// Exceeded limits.
    fn sibling_position(&self, node: &nimloth_xdm::Node) -> Result<usize> {
        let mut place = 1;
        if let Some(parent) = node.parent() {
            for sibling in parent.children() {
                self.budget().spend(1)?;
                if sibling == *node {
                    break;
                }
                place += usize::from(sibling.kind() == node.kind() && sibling.name() == node.name());
            }
        }
        Ok(place)
    }
    /// The implicit timezone, in minutes east of UTC.
    fn implicit_timezone(&self) -> i16;
    /// The current date and time, which stand still during one evaluation.
    fn clock(&self) -> &crate::Clock;
    /// What answers the calls of functions that were only declared.
    fn function_host(&self) -> Option<&dyn crate::FunctionHost> {
        None
    }
    /// The same for a program that an expression starts, if the host can be
    /// passed on.
    fn shared_function_host(&self) -> Option<&crate::SharedFunctionHost> {
        None
    }
    /// Calls a function item (including maps and arrays) with the given
    /// arguments, applying the function conversion rules.
    fn call_function(&mut self, function: &Item, args: Vec<Sequence>) -> Result<Sequence>;
    /// Looks up a function by name and arity for `fn:function-lookup`;
    /// `None` when no such function exists.
    fn lookup_function(&mut self, name: &nimloth_xdm::QName, arity: usize) -> Result<Option<Item>>;
    /// The external resources of the dynamic context.
    fn resources(&self) -> Option<&crate::Resources> {
        None
    }

    /// The default language.
    fn default_language(&self) -> &str {
        self.resources().map_or("en", crate::Resources::default_language)
    }

    /// The processor for `fn:transform`.
    fn transformer(&self) -> Option<std::sync::Arc<dyn crate::Transformer>> {
        self.resources().and_then(crate::Resources::transformer)
    }
    /// The processor for `fn:load-xquery-module`.
    fn module_loader(&self) -> Option<std::sync::Arc<dyn crate::ModuleLoader>> {
        self.resources().and_then(crate::Resources::module_loader)
    }
    /// A value that leaves the program which evaluates the expression: its
    /// functions can then be called from elsewhere.
    ///
    /// # Errors
    ///
    /// Exceeded limits.
    fn export(&self, value: Sequence) -> Result<Sequence> {
        Ok(value)
    }
    /// A document already loaded by `fn:doc` during this evaluation (so
    /// that repeated calls return the same node, §14.6.1).
    fn cached_document(&self, uri: &str) -> Option<nimloth_xdm::Node> {
        let _ = uri;
        None
    }
    /// Remembers a document loaded by `fn:doc`.
    fn cache_document(&mut self, uri: &str, document: nimloth_xdm::Node) {
        let _ = (uri, document);
    }
    /// The collation a statically known collation URI stands for (hosts
    /// may declare their own collation URIs as aliases of supported ones).
    fn collation_alias(&self, uri: &str) -> Option<&str> {
        let _ = uri;
        None
    }
    /// The namespace URI bound to `prefix` in the static context.
    fn resolve_prefix(&self, prefix: &str) -> Option<&str> {
        let _ = prefix;
        None
    }
    /// The decimal format with the given name (`None` for the default
    /// decimal format) from the static context.
    fn decimal_format(&self, name: Option<&nimloth_xdm::QName>) -> Option<&crate::DecimalFormat> {
        match name {
            None => Some(crate::DecimalFormat::standard()),
            Some(_) => None,
        }
    }
    /// Passes on a value given to `fn:trace`, with its label. What becomes
    /// of it is up to the host; by default it is ignored.
    fn trace(&mut self, value: &Sequence, label: Option<&str>) {
        let _ = (value, label);
    }
    /// The item that was the context item at the start of the whole
    /// expression (`fn:current` of XSLT).
    fn initial_item(&self) -> Option<&Item> {
        None
    }
    /// What the host language keeps for its own functions, such as the
    /// state of a transformation.
    fn host(&self) -> Option<std::rc::Rc<dyn std::any::Any>> {
        None
    }
    /// Lets the host change a document just loaded by `fn:doc` or
    /// `fn:collection` (XSLT removes whitespace). By default it is kept.
    fn prepare_document(&self, document: nimloth_xdm::Node) -> Result<nimloth_xdm::Node> {
        Ok(document)
    }
    /// Tells the host that a function such as `fn:unparsed-text` looks for the text at an absolute URI, and again when
    /// it `has_read` it.
    ///
    /// # Errors
    ///
    /// Any error ends the call of the function (XSLT: `err:XTDE1500` for a result).
    fn reads_text(&self, uri: &str, has_read: bool) -> Result<()> {
        let _ = (uri, has_read);
        Ok(())
    }
    /// The in-scope schema definitions, if the host is schema-aware.
    fn schema(&self) -> Option<&dyn nimloth_xdm::SchemaComponents> {
        None
    }
}

/// Returns the context item or raises `XPDY0002`.
pub(crate) fn require_context_item(ctx: &dyn FunctionContext) -> Result<Item> {
    ctx.context_item().cloned().ok_or_else(|| Error::new("XPDY0002", "the context item is absent"))
}
