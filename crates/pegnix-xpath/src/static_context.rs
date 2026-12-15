//! The static context (XPath 3.1 §2.1.1).

use std::collections::HashMap;
use std::sync::Arc;

use pegnix_functions::{DecimalFormat, FunctionLibrary};
use pegnix_xdm::chars::is_ncname;
use pegnix_xdm::{Error, PegnixCode, QName, Result, namespaces};

/// The static context used to compile an expression.
///
/// The defaults follow XPath 3.1 Appendix C.1: the prefixes `xml`, `xs`,
/// `xsi`, `fn`, `math`, `map`, `array` and `err` are predeclared, there is
/// no default element namespace, the default function namespace is `fn`,
/// and the default collation is the Unicode codepoint collation.
#[derive(Clone)]
pub struct StaticContext {
    namespaces: HashMap<String, String>,
    default_element_namespace: Option<String>,
    default_function_namespace: Option<String>,
    variables: Vec<QName>,
    functions: Arc<FunctionLibrary>,
    base_uri: Option<String>,
    max_stack_bytes: usize,
    decimal_formats: HashMap<Option<QName>, DecimalFormat>,
}

impl Default for StaticContext {
    fn default() -> Self {
        let namespaces = [
            ("xml", namespaces::XML),
            ("xs", namespaces::XS),
            ("xsi", namespaces::XSI),
            ("fn", namespaces::FN),
            ("math", namespaces::MATH),
            ("map", namespaces::MAP),
            ("array", namespaces::ARRAY),
            ("err", namespaces::ERR),
        ]
        .into_iter()
        .map(|(p, u)| (p.to_owned(), u.to_owned()))
        .collect();
        Self {
            namespaces,
            default_element_namespace: None,
            default_function_namespace: Some(namespaces::FN.to_owned()),
            variables: Vec::new(),
            functions: FunctionLibrary::standard(),
            base_uri: None,
            max_stack_bytes: pegnix_xdm::stack::DEFAULT_STACK_BUDGET,
            decimal_formats: HashMap::new(),
        }
    }
}

fn invalid(message: String) -> Error {
    Error::pegnix(PegnixCode::InvalidArgument, message)
}

impl StaticContext {
    /// A static context with the default settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Binds `prefix` to `uri`. The `xml` and `xmlns` prefixes cannot be
    /// rebound, and other prefixes cannot be bound to the XML namespaces.
    pub fn declare_namespace(&mut self, prefix: &str, uri: &str) -> Result<()> {
        if !is_ncname(prefix) {
            return Err(invalid(format!("'{prefix}' is not a valid namespace prefix")));
        }
        if prefix == "xml" || prefix == "xmlns" || uri == namespaces::XML || uri == namespaces::XMLNS {
            return Err(invalid(format!("the binding {prefix}={uri} is reserved")));
        }
        if uri.is_empty() {
            self.namespaces.remove(prefix);
        } else {
            self.namespaces.insert(prefix.to_owned(), uri.to_owned());
        }
        Ok(())
    }

    /// Sets the default namespace for element and type names.
    pub fn set_default_element_namespace(&mut self, uri: Option<&str>) {
        self.default_element_namespace = uri.filter(|u| !u.is_empty()).map(str::to_owned);
    }

    /// Sets the default function namespace.
    pub fn set_default_function_namespace(&mut self, uri: Option<&str>) {
        self.default_function_namespace = uri.filter(|u| !u.is_empty()).map(str::to_owned);
    }

    /// Declares an external variable that will be supplied at evaluation.
    pub fn declare_variable(&mut self, name: QName) {
        if !self.variables.contains(&name) {
            self.variables.push(name);
        }
    }

    /// Replaces the function library.
    pub fn set_functions(&mut self, functions: Arc<FunctionLibrary>) {
        self.functions = functions;
    }

    /// Sets the static base URI.
    pub fn set_base_uri(&mut self, uri: Option<&str>) {
        self.base_uri = uri.map(str::to_owned);
    }

    /// Resolves a prefix to a namespace URI.
    pub fn resolve_prefix(&self, prefix: &str) -> Option<&str> {
        self.namespaces.get(prefix).map(String::as_str)
    }

    /// The statically known namespaces.
    pub fn namespaces(&self) -> &HashMap<String, String> {
        &self.namespaces
    }

    /// The default element/type namespace.
    pub fn default_element_namespace(&self) -> Option<&str> {
        self.default_element_namespace.as_deref()
    }

    /// The default function namespace.
    pub fn default_function_namespace(&self) -> Option<&str> {
        self.default_function_namespace.as_deref()
    }

    /// The declared external variables.
    pub fn variables(&self) -> &[QName] {
        &self.variables
    }

    /// The function library.
    pub fn functions(&self) -> &Arc<FunctionLibrary> {
        &self.functions
    }

    /// Sets the stack budget (bytes) for parsing and compiling; deeper
    /// nesting raises `pgnx:PGNX0001`.
    pub fn set_max_stack_bytes(&mut self, bytes: usize) {
        self.max_stack_bytes = bytes;
    }

    /// The stack budget for parsing and compiling.
    pub fn max_stack_bytes(&self) -> usize {
        self.max_stack_bytes
    }

    /// The static base URI.
    pub fn base_uri(&self) -> Option<&str> {
        self.base_uri.as_deref()
    }

    /// Declares a decimal format for `fn:format-number`: `None` replaces
    /// the default (unnamed) decimal format.
    pub fn set_decimal_format(&mut self, name: Option<QName>, format: DecimalFormat) {
        self.decimal_formats.insert(name, format);
    }

    /// The decimal formats declared with [`StaticContext::set_decimal_format`].
    pub fn decimal_formats(&self) -> &HashMap<Option<QName>, DecimalFormat> {
        &self.decimal_formats
    }
}
