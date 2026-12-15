//! Assertions and type alternatives: the XPath parts of XSD 1.1
//! (Part 1 §3.12, §3.13; Part 2 §4.3.13).

use pegnix_xdm::{AtomicValue, Document, Error, Item, Node, QName, Result, Sequence};
use pegnix_xpath::{CompiledExpression, DynamicContext, StaticContext, compile};

/// A compiled test of `xs:assert`, `xs:assertion` or `xs:alternative`.
pub(crate) struct Assertion {
    test: CompiledExpression,
    /// The namespace bindings and default element namespace.
    context: (Vec<(Option<String>, String)>, Option<String>),
}

impl Assertion {
    /// Compiles `test` in the static context that `element`, the schema
    /// element carrying it, provides (§3.13.6.2). Only the
    /// built-in types and, for assertions, `$value` are in scope; `base_uri` is not exposed to keep
    /// schemas from reading files.
    pub(crate) fn compile(
        test: &str,
        element: &Node,
        default_namespace: Option<&str>,
        has_value: bool,
    ) -> Result<Self> {
        let mut context = StaticContext::new();
        for prefix in ["xs", "xsi", "fn", "math", "map", "array", "err"] {
            context.declare_namespace(prefix, "")?;
        }
        for (prefix, uri) in element.in_scope_namespaces() {
            if let Some(prefix) = prefix.filter(|p| p != "xml") {
                context.declare_namespace(&prefix, &uri)?;
            }
        }
        context.set_default_element_namespace(default_namespace);
        if has_value {
            context.declare_variable(QName::local("value"));
        }
        let mut bindings = element.in_scope_namespaces();
        bindings.sort();
        Ok(Self { test: compile(test, &context)?, context: (bindings, default_namespace.map(str::to_owned)) })
    }

    pub(crate) fn source(&self) -> &str {
        self.test.source()
    }

    /// Whether both are the same test (§3.8.6.3, type table equivalence).
    pub(crate) fn is_equivalent(&self, other: &Assertion) -> bool {
        self.source() == other.source() && self.context == other.context
    }

    fn evaluate(&self, context_item: Option<Item>, value: Sequence) -> Result<bool> {
        let mut context = DynamicContext::new();
        context.set_context_item(context_item);
        context.set_variable(QName::local("value"), value);
        match self.test.evaluate(&context).and_then(|v| v.effective_boolean_value()) {
            Ok(holds) => Ok(holds),
            // A dynamic error means the test is not satisfied, except that
            // running out of resources decides nothing.
            Err(e) if e.category() == pegnix_xdm::ErrorCategory::Limit => Err(e),
            Err(_) => Ok(false),
        }
    }

    /// Evaluates an `xs:assertion` facet: `$value` is the value, there is
    /// no context item.
    pub(crate) fn holds_for_value(&self, values: &[AtomicValue]) -> Result<bool> {
        self.evaluate(None, values.iter().cloned().map(Item::Atomic).collect())
    }

    /// Evaluates a test with the root of `tree` as the context item.
    pub(crate) fn holds_for_tree(&self, tree: &Document, values: &[AtomicValue]) -> Result<bool> {
        self.evaluate(Some(Item::Node(tree.root())), values.iter().cloned().map(Item::Atomic).collect())
    }
}

/// Wraps an error in the schema's expression as a schema error.
pub(crate) fn invalid_test(test: &str, e: &Error) -> String {
    format!("the XPath expression '{test}' is not valid: {e}")
}
