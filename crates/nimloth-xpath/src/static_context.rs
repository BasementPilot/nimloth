//! The static context (XPath 3.1 §2.1.1).

use std::collections::HashMap;
use std::sync::Arc;

use nimloth_functions::{DecimalFormat, FunctionLibrary};
use nimloth_xdm::chars::is_ncname;
use nimloth_xdm::types::ItemType;
use nimloth_xdm::{
    CancellationToken, Error, NimlothCode, QName, Result, SchemaComponents, SchemaType, WorkBudget, XmlVersion,
    namespaces,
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
    settings: QuerySettings,
    module: Option<Arc<ModuleSource>>,
    xml_version: XmlVersion,
}

impl std::fmt::Debug for StaticContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaticContext")
            .field("namespaces", &self.namespaces)
            .field("default_element_namespace", &self.default_element_namespace)
            .field("variables", &self.variables)
            .field("base_uri", &self.base_uri)
            .field("default_collation", &self.default_collation)
            .field("schema", &self.schema.is_some())
            .finish_non_exhaustive()
    }
}

/// What the prolog of an XQuery module can set (XQuery 3.1 §2.1.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuerySettings {
    /// Whether direct constructors keep whitespace between tags.
    pub preserve_space: bool,
    /// Whether copied nodes keep their types.
    pub preserve_types: bool,
    /// Whether copied elements keep the namespaces they do not use.
    pub preserve_namespaces: bool,
    /// Whether copied elements have the namespaces of their new parents.
    pub inherit_namespaces: bool,
    /// Whether the empty sequence comes last in `order by`.
    pub empty_greatest: bool,
}

impl Default for QuerySettings {
    fn default() -> Self {
        Self {
            preserve_space: false,
            preserve_types: true,
            preserve_namespaces: true,
            inherit_namespaces: true,
            empty_greatest: false,
        }
    }
}

/// The module that an expression is part of, for the places of errors.
#[derive(Debug)]
pub struct ModuleSource {
    /// Its text.
    pub text: Arc<str>,
    /// Its URI.
    pub uri: Option<Arc<str>>,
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
            max_stack_bytes: nimloth_xdm::stack::DEFAULT_STACK_BUDGET,
            decimal_formats: HashMap::new(),
            collations: HashMap::new(),
            default_collation: namespaces::CODEPOINT_COLLATION.to_owned(),
            schema: None,
            context_item_type: None,
            max_steps: u64::MAX,
            cancellation: None,
            compatible: false,
            settings: QuerySettings::default(),
            module: None,
            xml_version: XmlVersion::V1_0,
        }
    }
}

fn invalid(message: String) -> Error {
    Error::nimloth(NimlothCode::InvalidArgument, message)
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

    /// Sets the version of XML that expressions follow, XML 1.0 by default.
    /// With XML 1.1 strings can have the controls from U+0001 on: in
    /// literals, in XQuery as character references, and as results of
    /// functions such as `fn:codepoints-to-string`, `fn:parse-json` and
    /// `fn:unparsed-text`. Queries then also end lines at U+0085 and U+2028,
    /// and their constructors can undeclare prefixes (`xmlns:p=""`).
    ///
    /// Documents have a version of their own, and so does the output.
    pub fn set_xml_version(&mut self, version: XmlVersion) {
        self.xml_version = version;
    }

    /// The version of XML that expressions follow.
    pub fn xml_version(&self) -> XmlVersion {
        self.xml_version
    }

    /// The settings of XQuery.
    pub fn settings(&self) -> &QuerySettings {
        &self.settings
    }

    /// Changes the settings of XQuery.
    pub fn set_settings(&mut self, settings: QuerySettings) {
        self.settings = settings;
    }

    /// Sets the module that expressions are part of.
    pub fn set_module(&mut self, module: Option<Arc<ModuleSource>>) {
        self.module = module;
    }

    /// The module that expressions are part of.
    pub fn module(&self) -> Option<&Arc<ModuleSource>> {
        self.module.as_ref()
    }

    /// Removes a namespace, also one that is there from the start.
    pub fn remove_namespace(&mut self, prefix: &str) {
        self.namespaces.remove(prefix);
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
    /// nesting raises `nmlt:NMLT0001`.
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

    /// Lets `token` cancel compilations (`nmlt:NMLT0008`).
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
        nimloth_functions::Collation::from_uri(target)?;
        self.default_collation = uri.to_owned();
        Ok(())
    }

    /// The default collation URI.
    pub fn default_collation(&self) -> &str {
        &self.default_collation
    }

    /// The collation with a URI, which can be relative.
    ///
    /// # Errors
    ///
    /// `FOCH0002` for unknown collations.
    pub fn collation(&self, uri: &str) -> Result<nimloth_functions::Collation> {
        let absolute = match &self.base_uri {
            Some(base) if !nimloth_xdm::uri::is_absolute(uri) => nimloth_xdm::uri::resolve(base, uri),
            _ => None,
        };
        let uri = absolute.as_deref().unwrap_or(uri);
        nimloth_functions::Collation::from_uri(self.collations.get(uri).map_or(uri, String::as_str))
    }

    /// The default collation, if it is not the codepoint collation.
    pub(crate) fn default_collation_object(&self) -> Option<nimloth_functions::Collation> {
        match self.collation(&self.default_collation) {
            Ok(nimloth_functions::Collation::Codepoint) | Err(_) => None,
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
