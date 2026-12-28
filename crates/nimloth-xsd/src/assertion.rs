//! Assertions and type alternatives: the XPath parts of XSD 1.1
//! (Part 1 §3.12, §3.13; Part 2 §4.3.13).

use std::sync::{Arc, OnceLock};

use nimloth_functions::Resources;
use nimloth_xdm::{AtomicValue, Document, Error, Item, Node, QName, Result, Sequence, WorkBudget};
use nimloth_xpath::{CompiledExpression, DynamicContext, StaticContext, compile_within};

/// A compiled test of `xs:assert`, `xs:assertion` or `xs:alternative`.
pub(crate) struct Assertion {
    test: CompiledExpression,
    context: TestContext,
}

/// What else the meaning of a test depends on.
#[derive(PartialEq)]
struct TestContext {
    namespaces: Vec<(Option<String>, String)>,
    default_namespace: Option<String>,
    base_uri: Option<String>,
}

impl Assertion {
    /// Compiles `test` in the static context that `element`, the schema
    /// element carrying it, provides (§3.13.6.2). Only the
    /// built-in types and, for assertions, `$value` are in scope. No
    /// documents are available, so that schemas cannot read files.
    pub(crate) fn compile(
        test: &str,
        element: &Node,
        default_namespace: Option<&str>,
        has_value: bool,
        budget: &WorkBudget,
    ) -> Result<Self> {
        let mut bindings = element.in_scope_namespaces();
        // They are copied several times.
        budget.spend(16)?;
        budget.spend_items(bindings.len().saturating_mul(2))?;
        let mut context = StaticContext::new();
        for prefix in ["xs", "xsi", "fn", "math", "map", "array", "err"] {
            context.declare_namespace(prefix, "")?;
        }
        for (prefix, uri) in &bindings {
            if let Some(prefix) = prefix.as_ref().filter(|p| *p != "xml") {
                context.declare_namespace(prefix, uri)?;
            }
        }
        context.set_default_element_namespace(default_namespace);
        let base_uri = element.base_uri_within(budget)?;
        context.set_base_uri(base_uri.as_deref());
        if has_value {
            context.declare_variable(QName::local("value"));
        }
        bindings.sort();
        // The base URI matters only for tests that can ask for it.
        let base_uri =
            base_uri.filter(|_| ["-uri", "collection", "doc", "json", "parse"].iter().any(|f| test.contains(f)));
        let test = compile_within(test, &context, budget)?;
        let default_namespace = default_namespace.map(str::to_owned);
        Ok(Self { test, context: TestContext { namespaces: bindings, default_namespace, base_uri } })
    }

    pub(crate) fn source(&self) -> &str {
        self.test.source()
    }

    /// Whether both are the same test (§3.8.6.3, type table equivalence).
    pub(crate) fn is_equivalent(&self, other: &Assertion) -> bool {
        self.source() == other.source() && self.context == other.context
    }

    fn evaluate(&self, context_item: Option<Item>, value: Sequence, budget: &WorkBudget) -> Result<bool> {
        let mut context = DynamicContext::new();
        context.set_context_item(context_item);
        context.set_variable(QName::local("value"), value);
        context.set_resources(resources());
        match self.test.evaluate_within(&context, budget).and_then(|v| v.effective_boolean_value()) {
            Ok(holds) => Ok(holds),
            // A dynamic error means the test is not satisfied, except that
            // running out of resources decides nothing.
            Err(e) if e.category() == nimloth_xdm::ErrorCategory::Limit => Err(e),
            Err(_) => Ok(false),
        }
    }

    /// Evaluates an `xs:assertion` facet: `$value` is the value, there is
    /// no context item.
    pub(crate) fn holds_for_value(&self, values: &[AtomicValue], budget: &WorkBudget) -> Result<bool> {
        self.evaluate(None, values.iter().cloned().map(Item::Atomic).collect(), budget)
    }

    /// Evaluates a test with the root of `tree` as the context item.
    pub(crate) fn holds_for_tree(&self, tree: &Document, values: &[AtomicValue], budget: &WorkBudget) -> Result<bool> {
        self.evaluate(Some(Item::Node(tree.root())), values.iter().cloned().map(Item::Atomic).collect(), budget)
    }
}

/// The default collection is empty (§3.13.4.1); there is nothing else.
fn resources() -> Arc<Resources> {
    static RESOURCES: OnceLock<Arc<Resources>> = OnceLock::new();
    Arc::clone(RESOURCES.get_or_init(|| {
        let mut resources = Resources::default();
        resources.add_collection(None, Vec::new());
        Arc::new(resources)
    }))
}

/// Wraps an error in the schema's expression as a schema error.
pub(crate) fn invalid_test(test: &str, e: &Error) -> String {
    format!("the XPath expression '{test}' is not valid: {e}")
}
