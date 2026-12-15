//! The static context (XPath 3.1 §2.1.1).

use std::collections::HashMap;
use std::sync::Arc;

use pegnix_functions::{DecimalFormat, FunctionLibrary};
use pegnix_xdm::chars::is_ncname;
use pegnix_xdm::types::ItemType;
use pegnix_xdm::{
    CancellationToken, Error, PegnixCode, QName, Result, SchemaComponents, SchemaType, WorkBudget, namespaces,
};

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
    collations: HashMap<String, String>,
    default_collation: String,
    schema: Option<Arc<dyn SchemaComponents>>,
    context_item_type: Option<ItemType>,
    max_steps: u64,
    cancellation: Option<CancellationToken>,
    compatible: bool,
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
            collations: HashMap::new(),
            default_collation: namespaces::CODEPOINT_COLLATION.to_owned(),
            schema: None,
            context_item_type: None,
            max_steps: u64::MAX,
            cancellation: None,
            compatible: false,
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

    /// Sets the namespace that functions find for the empty prefix, such as
    /// `fn:element-available` in XSLT. Names in expressions do not use it
    /// (see [`StaticContext::set_default_element_namespace`]).
    pub fn set_default_namespace(&mut self, uri: &str) {
        self.namespaces.insert(String::new(), uri.to_owned());
    }

    /// Removes all namespaces except that of `xml`, for languages where
    /// programs declare them all.
    pub fn clear_namespaces(&mut self) {
        self.namespaces.retain(|p, _| p == "xml");
    }

    /// Turns the XPath 1.0 compatibility mode on (§2.1.1). It is off by
    /// default.
    pub fn set_compatible(&mut self, compatible: bool) {
        self.compatible = compatible;
    }

    /// Whether the XPath 1.0 compatibility mode is on.
    pub fn is_compatible(&self) -> bool {
        self.compatible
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

    /// Sets the in-scope schema definitions: types, element and attribute
    /// declarations that expressions may refer to by name.
    pub fn set_schema(&mut self, schema: Option<Arc<dyn SchemaComponents>>) {
        self.schema = schema;
    }

    /// The in-scope schema definitions other than the built-in types.
    pub fn schema(&self) -> Option<&Arc<dyn SchemaComponents>> {
        self.schema.as_ref()
    }

    /// The in-scope schema type `name`, built-in or user-defined.
    pub fn schema_type(&self, name: &QName) -> Option<Arc<SchemaType>> {
        if name.namespace() == Some(namespaces::XS) {
            return SchemaType::builtin(name.local_name());
        }
        self.schema.as_ref()?.type_definition(name)
    }

    /// Declares the static type of the context item (§2.1.1) with an item
    /// type such as `document-node()`, `element(a)` or `xs:string`. Its names
    /// are resolved with the namespaces and the schema set so far.
    ///
    /// Compiling then reports the errors that every context item of this
    /// type leads to, such as `XPTY0020` for a path that starts from an
    /// atomic value. Evaluation checks the context item (`XPTY0004`).
    ///
    /// # Errors
    ///
    /// Those of a type in an expression, such as `XPST0003` and `XPST0051`.
    pub fn declare_context_item(&mut self, item_type: &str) -> Result<()> {
        self.context_item_type = Some(crate::parser::parse_item_type(item_type, self)?);
        Ok(())
    }

    /// The declared type of the context item.
    pub fn context_item_type(&self) -> Option<&ItemType> {
        self.context_item_type.as_ref()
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

    /// Sets how many steps compiling may take (see [`WorkBudget`]);
    /// `err:XPDY0130` beyond. There is no limit by default.
    pub fn set_max_steps(&mut self, steps: u64) {
        self.max_steps = steps;
    }

    /// Lets `token` cancel compilations (`pgnx:PGNX0008`).
    pub fn set_cancellation(&mut self, token: Option<CancellationToken>) {
        self.cancellation = token;
    }

    /// A budget for one compilation.
    pub(crate) fn budget(&self) -> WorkBudget {
        WorkBudget::new(self.max_steps).with_cancellation(self.cancellation.clone())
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

    /// Declares a statically known collation URI `uri` that stands for the
    /// supported collation `target` (the codepoint, HTML ASCII
    /// case-insensitive or a UCA collation URI).
    pub fn declare_collation(&mut self, uri: &str, target: &str) {
        self.collations.insert(uri.to_owned(), target.to_owned());
    }

    /// Sets the default collation (XPath 3.1 §2.1.1). It must be a
    /// supported collation URI or a declared one (`FOCH0002` otherwise).
    pub fn set_default_collation(&mut self, uri: &str) -> Result<()> {
        let target = self.collations.get(uri).map_or(uri, String::as_str);
        pegnix_functions::Collation::from_uri(target)?;
        self.default_collation = uri.to_owned();
        Ok(())
    }

    /// The default collation URI.
    pub fn default_collation(&self) -> &str {
        &self.default_collation
    }

    /// The default collation, if it is not the codepoint collation.
    pub(crate) fn default_collation_object(&self) -> Option<pegnix_functions::Collation> {
        let target =
            self.collations.get(&self.default_collation).map_or(self.default_collation.as_str(), String::as_str);
        match pegnix_functions::Collation::from_uri(target) {
            Ok(pegnix_functions::Collation::Codepoint) | Err(_) => None,
            Ok(c) => Some(c),
        }
    }

    /// The collation URIs declared with [`StaticContext::declare_collation`].
    pub fn collations(&self) -> &HashMap<String, String> {
        &self.collations
    }

    /// The decimal formats declared with [`StaticContext::set_decimal_format`].
    pub fn decimal_formats(&self) -> &HashMap<Option<QName>, DecimalFormat> {
        &self.decimal_formats
    }
}
