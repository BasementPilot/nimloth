//! Reading stylesheet modules and the static phase: `xsl:include`,
//! `xsl:import`, `use-when`, shadow attributes, static variables (§3.11 to
//! §3.13, §9.6, §9.7).

use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::{FunctionLibrary, Resources, convert_argument, unusable_document};
use nimloth_xdm::chars::{is_xml_whitespace, trim_xml_whitespace};
use nimloth_xdm::stack::StackGuard;
use nimloth_xdm::{
    Error, ErrorCategory, Node, NodeKind, QName, Result, SchemaComponents, Sequence, WorkBudget, XmlVersion,
    namespaces, uri,
};
use nimloth_xml::ParseOptions;
use nimloth_xpath::{DynamicContext, EvaluationLimits, PreparedContext, StaticContext, compile_within};

use crate::avt;
use crate::tree::{Child, Content, Elem, Scope, XSL, content, error, locate_at, origin};

/// How many nodes can come from modules that are read more than once: a few which import each other twice lead to
/// exponentially many.
pub(crate) const MAX_REPEATED: usize = 1_000_000;
/// What a module takes beside its nodes.
pub(crate) const NODES_PER_MODULE: usize = 200;

/// A stylesheet module.
pub(crate) struct Module {
    /// `xsl:stylesheet`, `xsl:transform` or `xsl:package`.
    pub root: Rc<Elem>,
    pub top: Vec<Top>,
}

/// A part of a module.
pub(crate) enum Top {
    Elem(Rc<Elem>),
    Include(Module),
    Import(Module),
}

/// A static variable and the place of its declaration.
#[derive(Clone)]
struct StaticVariable {
    value: Sequence,
    is_param: bool,
    /// The modules from the outermost that were imported, not included.
    imports: Vec<usize>,
}

/// Reads the modules of one package.
pub(crate) struct Loader<'a> {
    resources: &'a Resources,
    /// The same for the evaluation of static expressions.
    shared_resources: std::cell::OnceCell<Arc<Resources>>,
    parameters: &'a HashMap<QName, Sequence>,
    library: Arc<FunctionLibrary>,
    budget: &'a WorkBudget,
    guard: StackGuard,
    schema: Option<Arc<dyn SchemaComponents>>,
    variables: HashMap<QName, StaticVariable>,
    /// The modules being read, from the outermost.
    open: Vec<String>,
    /// All that were read.
    read: HashSet<String>,
    /// How many nodes come from those that were read before.
    repeated: usize,
    imports: Vec<usize>,
    next_import: usize,
    /// The base URI for modules that have none.
    base: Option<String>,
    xml_version: XmlVersion,
    /// The last different scopes, the newest first.
    recent_scopes: VecDeque<Rc<Scope>>,
}

impl<'a> Loader<'a> {
    pub fn new(
        resources: &'a Resources,
        parameters: &'a HashMap<QName, Sequence>,
        library: Arc<FunctionLibrary>,
        budget: &'a WorkBudget,
        guard: StackGuard,
        base: Option<String>,
        xml_version: XmlVersion,
    ) -> Self {
        Self {
            resources,
            shared_resources: std::cell::OnceCell::new(),
            parameters,
            library,
            budget,
            guard,
            schema: None,
            variables: HashMap::new(),
            open: Vec::new(),
            read: HashSet::new(),
            repeated: 0,
            imports: Vec::new(),
            next_import: 0,
            base,
            xml_version,
            recent_scopes: VecDeque::new(),
        }
    }

    /// The values of the static variables, by name.
    pub fn static_variables(&self) -> HashMap<QName, Sequence> {
        self.variables.iter().map(|(n, v)| (n.clone(), v.value.clone())).collect()
    }

    /// Reads a package or the outermost module of a stylesheet.
    pub fn load(&mut self, element: &Node) -> Result<Module> {
        if let Some(uri) = element.root().document_uri() {
            self.open.push(format!("{uri}#"));
        }
        self.module(element)
    }

    /// Reads the module whose outermost element is `element`.
    fn module(&mut self, element: &Node) -> Result<Module> {
        let scope = Rc::new(Scope::outermost(element.base_uri().or_else(|| self.base.clone()), self.xml_version));
        let Some(name) = element.name().filter(|n| n.namespace() == Some(XSL)) else {
            return self.simplified(element, &scope).map_err(|e| locate_at(e, element, None));
        };
        if !matches!(name.local_name(), "stylesheet" | "transform" | "package") {
            let error = error("XTSE0010", format!("xsl:{} is not a stylesheet", name.local_name()));
            return Err(locate_at(error, element, None));
        }
        let Some((shell, preserve)) = self.shell(element, &scope, false).map_err(|e| locate_at(e, element, None))?
        else {
            // Nothing is left, so that there are no declarations.
            let scope = Rc::new(Scope::outermost(element.base_uri().or_else(|| self.base.clone()), self.xml_version));
            let root =
                synthetic("stylesheet", vec![(QName::local("version"), "3.0".to_owned())], Vec::new(), &scope, element);
            return Ok(Module { root: Rc::new(root), top: Vec::new() });
        };
        if shell.attr("version").is_none() {
            return Err(shell.error("XTSE0010", "the attribute 'version' is missing"));
        }
        crate::compile::check_attributes(&shell)?;
        let mut top = Vec::new();
        for item in content(element, preserve) {
            let node = match item {
                Content::Text(text) if text.chars().all(is_xml_whitespace) => continue,
                Content::Text(_) => {
                    return Err(shell.error("XTSE0120", "text is not permitted at the top level"));
                }
                Content::Elem(node) => node,
            };
            let Some(elem) = self.element(&node, &shell.scope, preserve)? else { continue };
            if elem.name.namespace().is_none() {
                return Err(elem.error("XTSE0130", "must be in a namespace at the top level"));
            }
            match elem.xsl() {
                Some(kind @ ("include" | "import")) => {
                    crate::compile::check_attributes(&elem)?;
                    if !elem.children.is_empty() {
                        return Err(elem.error("XTSE0260", "must be empty"));
                    }
                    let import = kind == "import";
                    let module = self.referenced(&elem, import)?;
                    top.push(if import { Top::Import(module) } else { Top::Include(module) });
                }
                _ => {
                    if matches!(elem.xsl(), Some("variable" | "param")) && elem.flag("static") == Some(true) {
                        self.static_variable(&elem).map_err(|e| locate_at(e, &elem.node, None))?;
                    }
                    top.push(Top::Elem(Rc::new(elem)));
                }
            }
        }
        check_extensions(&shell)?;
        Ok(Module { root: Rc::new(shell), top })
    }

    /// A literal result element as a stylesheet (§3.8).
    fn simplified(&mut self, element: &Node, scope: &Rc<Scope>) -> Result<Module> {
        let name = element.name().map(QName::lexical).unwrap_or_default();
        if element.attribute(Some(XSL), "version").is_none() {
            let is_stylesheet = |n: &&QName| matches!(n.local_name(), "stylesheet" | "transform" | "package");
            let reason = match element.name().filter(is_stylesheet) {
                Some(name) => match name.namespace() {
                    Some(other) => format!("its namespace is '{other}', and that of XSLT is '{XSL}'"),
                    None => format!("it has no namespace, and that of XSLT is '{XSL}'"),
                },
                None => "it has no attribute xsl:version".to_owned(),
            };
            return Err(error("XTSE0150", format!("<{name}> is not a stylesheet: {reason}")));
        }
        let Some(body) = self.element(element, scope, false)? else {
            return Err(error("XTSE0150", "use-when excludes the whole stylesheet"));
        };
        let scope = Rc::clone(&body.scope);
        let matching = vec![(QName::local("match"), "/".to_owned())];
        let template = synthetic("template", matching, vec![Child::Elem(Rc::new(body))], &scope, element);
        let root =
            synthetic("stylesheet", vec![(QName::local("version"), "3.0".to_owned())], Vec::new(), &scope, element);
        Ok(Module { root: Rc::new(root), top: vec![Top::Elem(Rc::new(template))] })
    }

    /// The module that `xsl:include` or `xsl:import` refers to.
    fn referenced(&mut self, elem: &Elem, import: bool) -> Result<Module> {
        let href = trim_xml_whitespace(elem.required("href")?);
        let (document, fragment) = match href.split_once('#') {
            Some((d, f)) => (d, Some(f)),
            None => (href, None),
        };
        let absolute = match &elem.scope.base {
            _ if uri::is_absolute(document) => Some(document.to_owned()),
            Some(base) if document.is_empty() => Some(base.split('#').next().unwrap_or(base).to_owned()),
            Some(base) => uri::resolve(base, document),
            None => None,
        };
        let not_found = |reason: &str| elem.error("XTSE0165", format!("cannot read '{href}': {reason}"));
        let absolute = absolute.ok_or_else(|| not_found("the base URI is unknown"))?;
        let key = format!("{absolute}#{}", fragment.unwrap_or_default());
        if self.open.contains(&key) {
            let code = if import { "XTSE0210" } else { "XTSE0180" };
            return Err(elem.error(code, format!("'{href}' includes or imports itself")));
        }
        let root = read_document(self.resources, &absolute, self.budget).map_err(|e| match e.location() {
            _ if is_limit(&e) => e,
            // Such as an entity of a DTD that is not loaded.
            Some(_) if e.category() == ErrorCategory::Unsupported => {
                not_found("something in it is not supported").with_cause(e.in_document(&absolute))
            }
            // The mistake is in the module.
            Some(_) => not_found("it is not well-formed").with_cause(e.in_document(&absolute)),
            None => not_found(e.message()),
        })?;
        let element = match fragment.filter(|f| !f.is_empty()) {
            None => document_element(&root),
            Some(pointer) => self::fragment(&root, pointer, self.budget)
                .map_err(|e| if is_limit(&e) { e } else { not_found(e.message()) })?,
        };
        let element = element.ok_or_else(|| not_found("there is no such element"))?;
        if element.name().is_some_and(|n| n.is(Some(XSL), "package")) {
            return Err(elem.error("XTSE0165", "a package cannot be included or imported"));
        }
        if !self.read.insert(key.clone()) {
            self.repeated = self.repeated.saturating_add(root.document().node_count()).saturating_add(NODES_PER_MODULE);
            if self.repeated > MAX_REPEATED {
                return Err(Error::limit("modules of the stylesheet are included or imported too often"));
            }
        }
        self.open.push(key);
        if import {
            self.next_import += 1;
            self.imports.push(self.next_import);
        }
        let module = self.module(&element);
        if import {
            self.imports.pop();
        }
        self.open.pop();
        module
    }

    /// An element with its attributes, but without content. The second part
    /// of the result tells whether whitespace is preserved in it. `None` if
    /// `use-when` excludes it.
    fn shell(&mut self, node: &Node, parent: &Rc<Scope>, preserve: bool) -> Result<Option<(Elem, bool)>> {
        let name = node.name().cloned().unwrap_or_else(|| QName::local(""));
        let is_xsl = name.namespace() == Some(XSL);
        // The attributes of XSLT elements have no namespace, those of
        // others have that of XSLT.
        let standard = |local: &str| {
            let namespace = if is_xsl { None } else { Some(XSL) };
            node.attribute(namespace, local).map(|a| a.string_value())
        };
        let mut scope = inner_scope(node, parent);
        let mut attributes: Vec<(QName, String)> =
            node.attributes().filter_map(|a| Some((a.name()?.clone(), a.string_value()))).collect();
        // First those that matter to expressions on the element itself.
        let shadow = |local: &str| standard(&format!("_{local}")).filter(|_| is_xsl);
        for local in ["version", "xpath-default-namespace", "default-collation"] {
            let shadowed = match shadow(local) {
                Some(template) => Some(self.template(node, &template, scope.as_ref().unwrap_or(parent))?),
                None => None,
            };
            // The attribute of xsl:output is a serialization parameter.
            if local == "version" && is_xsl && name.local_name() == "output" {
                continue;
            }
            if let Some(value) = shadowed.or_else(|| standard(local)) {
                standard_attribute(scope.get_or_insert_with(|| parent.copy()), local, &value)?;
            }
        }
        let unknown = crate::syntax::find(name.local_name()).is_none();
        let expression = match shadow("use-when") {
            Some(template) => Some(self.template(node, &template, scope.as_ref().unwrap_or(parent))?),
            None => standard("use-when"),
        };
        if let Some(expression) = expression {
            let value = match self.evaluate(node, &expression, scope.as_ref().unwrap_or(parent)) {
                Ok(value) => value,
                // Nothing is known about elements of later versions.
                Err(_) if is_xsl && unknown && scope.as_ref().unwrap_or(parent).is_forwards() => return Ok(None),
                Err(error) => return Err(error),
            };
            if !value.effective_boolean_value().map_err(|e| locate_at(e, node, Some(&expression)))? {
                return Ok(None);
            }
        }
        if is_xsl && attributes.iter().any(|(n, _)| is_shadow(n)) {
            let mut shadows = Vec::new();
            for (n, v) in attributes.iter().filter(|(n, _)| is_shadow(n)) {
                let local = n.local_name().strip_prefix('_').unwrap_or_default();
                shadows.push((QName::local(local), self.template(node, v, scope.as_ref().unwrap_or(parent))?));
            }
            attributes.retain(|(n, _)| !is_shadow(n) && !shadows.iter().any(|(s, _)| s == n));
            attributes.extend(shadows);
        }
        for (n, value) in &attributes {
            let applies = if is_xsl { n.namespace().is_none() } else { n.namespace() == Some(XSL) };
            let others = [
                "default-mode",
                "default-validation",
                "exclude-result-prefixes",
                "expand-text",
                "extension-element-prefixes",
            ];
            if applies && others.contains(&n.local_name()) {
                standard_attribute(scope.get_or_insert_with(|| parent.copy()), n.local_name(), value)?;
            }
        }
        if let Some(names) = node.attribute(Some(crate::ORIGIN), "variables") {
            let scope = scope.get_or_insert_with(|| parent.copy());
            let mut variables = HashMap::new();
            let names = names.string_value();
            let mut names = names.split_ascii_whitespace();
            while let (Some(name), Some(meant)) = (names.next(), names.next()) {
                let meant = if meant == "-" { None } else { Some(scope.qname(meant, "XTSE0020")?) };
                variables.insert(scope.qname(name, "XTSE0020")?, meant);
            }
            scope.variables = Some(Rc::new(variables));
        }
        let preserve = match node.attribute(Some(namespaces::XML), "space").map(|a| a.string_value()).as_deref() {
            Some("preserve") => true,
            Some("default") => false,
            _ => preserve,
        };
        let scope = scope.map_or_else(|| Rc::clone(parent), |scope| self.known_scope(scope, parent));
        Ok(Some((Elem { name, attributes, children: Vec::new(), scope, node: node.clone() }, preserve)))
    }

    /// The scope around an element or one of the last ones, if they are the same as a new one. Generated stylesheets
    /// can have attributes such as `version` on every element.
    fn known_scope(&mut self, scope: Scope, parent: &Rc<Scope>) -> Rc<Scope> {
        const RECENT: usize = 4;
        if let Some(known) = std::iter::once(parent).chain(&self.recent_scopes).find(|known| scope.is_like(known)) {
            return Rc::clone(known);
        }
        let scope = Rc::new(scope);
        self.recent_scopes.truncate(RECENT - 1);
        self.recent_scopes.push_front(Rc::clone(&scope));
        scope
    }

    /// Reads an element with all that is in it.
    fn element(&mut self, node: &Node, parent: &Rc<Scope>, preserve: bool) -> Result<Option<Elem>> {
        if self.guard.exhausted() {
            return Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, "the stylesheet is nested too deeply"));
        }
        self.budget.spend(1)?;
        let Some((mut elem, preserve)) = self.shell(node, parent, preserve).map_err(|e| locate_at(e, node, None))?
        else {
            return Ok(None);
        };
        if elem.is("import-schema") {
            return Ok(Some(elem));
        }
        for item in content(node, preserve) {
            match item {
                // The text around an excluded element is one text node.
                Content::Text(text) => match elem.children.last_mut() {
                    Some(Child::Text(before)) => before.push_str(&text),
                    _ => elem.children.push(Child::Text(text)),
                },
                Content::Elem(node) => {
                    if let Some(child) = self.element(&node, &elem.scope, preserve)? {
                        elem.children.push(Child::Elem(Rc::new(child)));
                    }
                }
            }
        }
        if parent.extensions.len() != elem.scope.extensions.len() {
            check_extensions(&elem)?;
        }
        Ok(Some(elem))
    }

    /// The static context of static expressions (§9.7).
    fn context(&self, scope: &Scope) -> Result<StaticContext> {
        let mut context = static_context(scope, &self.library)?;
        // The compatibility and the default collation are not those of the stylesheet there.
        context.set_compatible(false);
        context.set_default_collation(namespaces::CODEPOINT_COLLATION)?;
        context.set_schema(self.schema.clone());
        Ok(context)
    }

    /// The value of an expression on an element.
    fn evaluate(&self, node: &Node, expression: &str, scope: &Scope) -> Result<Sequence> {
        self.value(node, expression, scope).map_err(|e| locate_at(e, node, Some(expression)))
    }

    fn value(&self, node: &Node, expression: &str, scope: &Scope) -> Result<Sequence> {
        let mut context = self.context(scope)?;
        let mut dynamic = DynamicContext::new();
        if expression.contains('$') {
            // There can be many others.
            self.budget.spend_items(self.variables.len() / 16)?;
            for (name, variable) in self.variables.iter().filter(|(name, _)| expression.contains(name.local_name())) {
                context.declare_variable(name.clone());
                dynamic.set_variable(name.clone(), variable.value.clone());
            }
        }
        let expression = compile_within(expression, &context, self.budget)?;
        dynamic.set_resources(Arc::clone(self.shared_resources.get_or_init(|| Arc::new(self.resources.clone()))));
        let value = expression.evaluate_within(&dynamic, self.budget)?;
        // Functions in the value can be called elsewhere.
        expression.set_origin(Arc::new(origin(node)));
        Ok(value)
    }

    /// The value of a shadow attribute.
    fn template(&self, node: &Node, value: &str, scope: &Scope) -> Result<String> {
        let mut out = String::new();
        for part in avt::parse(value)? {
            match part {
                avt::Part::Text(text) => out.push_str(&text),
                avt::Part::Expression(expression) if avt::is_blank(&expression) => {}
                avt::Part::Expression(expression) => {
                    let value = self.evaluate(node, &expression, scope)?;
                    let strings: Vec<String> = value.atomize()?.iter().map(|a| a.string_value()).collect();
                    out.push_str(&strings.join(" "));
                }
            }
        }
        Ok(out)
    }

    /// Evaluates a static variable or parameter (§9.7).
    fn static_variable(&mut self, elem: &Elem) -> Result<()> {
        crate::compile::check_attributes(elem)?;
        if elem.attr("visibility").is_some_and(|v| trim_xml_whitespace(v) != "private") {
            return Err(elem.error("XTSE0020", "a static variable is always private"));
        }
        let is_param = elem.is("param");
        let name = elem.qname(elem.required("name")?)?;
        if !elem.children.is_empty() {
            let code = if elem.attr("select").is_some() { "XTSE0620" } else { "XTSE0010" };
            return Err(elem.error(code, "a static variable must be empty and have a select attribute"));
        }
        let required = elem.flag("required") == Some(true);
        if required && elem.attr("select").is_some() {
            return Err(elem.error("XTSE0010", "a required parameter has no default value"));
        }
        let given = if is_param { self.parameters.get(&name).cloned() } else { None };
        let is_given = given.is_some();
        let is_missing = !is_given && elem.attr("select").is_none();
        let mut value = match (given, elem.attr("select")) {
            (Some(value), _) => value,
            (None, Some(select)) => self.evaluate(&elem.node, select, &elem.scope)?,
            (None, None) if !is_param => return Err(elem.error("XTSE0010", "the attribute 'select' is missing")),
            (None, None) if required => {
                return Err(elem.error("XTDE0050", format!("no value for the parameter ${}", name.lexical())));
            }
            (None, None) if elem.attr("as").is_some() => Sequence::empty(),
            (None, None) => Sequence::from(""),
        };
        if let Some(ty) = elem.attr("as") {
            let ty = PreparedContext::new(self.context(&elem.scope)?).parse_sequence_type(ty)?;
            let code = if is_given || is_param { "XTTE0590" } else { "XTTE0570" };
            value = convert_argument(value, &ty, &EvaluationLimits::default(), self.budget).map_err(|e| {
                match e.is("XPTY0004") {
                    // A type without the empty sequence makes it mandatory.
                    true if is_missing => {
                        elem.error("XTDE0050", format!("no value for the parameter ${}", name.lexical()))
                    }
                    true => elem.error(code, e.message()),
                    false => e,
                }
            })?;
        }
        if let Some(existing) = self.variables.get(&name) {
            if existing.imports == self.imports {
                return Err(elem.error("XTSE0630", format!("${} is declared twice", name.lexical())));
            }
            // The one of the importing module has the higher precedence.
            if self.imports.starts_with(&existing.imports) {
                return Ok(());
            }
            if existing.is_param != is_param || !is_same(&existing.value, &value) {
                let message = format!("the static variable ${} has another declaration", name.lexical());
                return Err(elem.error("XTSE3450", message));
            }
        }
        self.variables.insert(name, StaticVariable { value, is_param, imports: self.imports.clone() });
        Ok(())
    }
}

fn is_shadow(name: &QName) -> bool {
    name.namespace().is_none() && name.local_name().starts_with('_')
}

fn is_same(a: &Sequence, b: &Sequence) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(a, b)| match (a.as_atomic(), b.as_atomic()) {
            // Identical values also have the same type (§9.6).
            (Some(a), Some(b)) => nimloth_xdm::same_key(a, b) && a.type_name() == b.type_name(),
            (None, None) => a.as_node().is_some() && a.as_node() == b.as_node(),
            _ => false,
        })
}

/// An element that the stylesheet does not have itself.
fn synthetic(
    name: &str,
    attributes: Vec<(QName, String)>,
    children: Vec<Child>,
    scope: &Rc<Scope>,
    node: &Node,
) -> Elem {
    let name = QName::with_prefix(Some("xsl"), Some(XSL), name);
    Elem { name, attributes, children, scope: Rc::clone(scope), node: node.clone() }
}

/// The scope in `node`, if its namespaces or its base URI are not those
/// around it.
fn inner_scope(node: &Node, parent: &Scope) -> Option<Scope> {
    let mut scope = None;
    let declarations = node.namespace_declarations();
    if parent.namespaces.is_empty() {
        let new = scope.get_or_insert_with(|| parent.copy());
        for (prefix, uri) in node.in_scope_namespaces() {
            Arc::make_mut(&mut new.namespaces).insert(prefix.unwrap_or_default(), uri);
        }
    } else if !declarations.is_empty() {
        let new = scope.get_or_insert_with(|| parent.copy());
        for (prefix, uri) in declarations {
            Arc::make_mut(&mut new.namespaces).insert(prefix.unwrap_or_default().to_owned(), uri.to_owned());
        }
    }
    if node.attribute(Some(namespaces::XML), "base").is_some() || node.entity_base_uri().is_some() {
        scope.get_or_insert_with(|| parent.copy()).base = node.base_uri();
    }
    scope
}

/// Applies a standard attribute (§3.4).
fn standard_attribute(scope: &mut Scope, name: &str, value: &str) -> Result<()> {
    let invalid = |code: &str| error(code, format!("'{value}' is not a valid value of {name}"));
    match name {
        "version" => {
            let version = nimloth_xdm::atomic::cast_from_str(value, nimloth_xdm::AtomicType::Decimal)
                .ok()
                .and_then(|v| v.to_f64())
                .ok_or_else(|| invalid("XTSE0110"))?;
            scope.version = (version * 100.0).clamp(0.0, 1e9) as u32;
        }
        "xpath-default-namespace" => {
            scope.xpath_namespace = Some(trim_xml_whitespace(value).to_owned()).filter(|v| !v.is_empty());
        }
        "default-collation" => {
            let found = value.split_ascii_whitespace().find_map(|uri| {
                let absolute = match &scope.base {
                    Some(base) if !uri::is_absolute(uri) => uri::resolve(base, uri)?,
                    _ => uri.to_owned(),
                };
                nimloth_functions::Collation::from_uri(&absolute).ok().map(|_| absolute)
            });
            let found = found.ok_or_else(|| invalid("XTSE0125"))?;
            scope.collation = Some(found).filter(|uri| uri != namespaces::CODEPOINT_COLLATION);
        }
        "default-mode" => {
            scope.default_mode = match trim_xml_whitespace(value) {
                "#unnamed" => None,
                name => Some(scope.qname(name, "XTSE0020")?),
            };
        }
        "default-validation" => {
            scope.preserve = match trim_xml_whitespace(value) {
                "preserve" => true,
                "strip" => false,
                _ => return Err(invalid("XTSE0020")),
            };
        }
        "expand-text" => {
            scope.expand_text = crate::syntax::boolean(value).ok_or_else(|| invalid("XTSE0020"))?;
        }
        "exclude-result-prefixes" => {
            let uris = prefixes(scope, value, "XTSE0808")?;
            Arc::make_mut(&mut scope.excluded).extend(uris);
        }
        "extension-element-prefixes" => {
            let uris = prefixes(scope, value, "XTSE1430")?;
            Arc::make_mut(&mut scope.extensions).extend(uris.iter().cloned());
            Arc::make_mut(&mut scope.excluded).extend(uris);
        }
        _ => {}
    }
    Ok(())
}

/// `XTSE0085`
fn check_extensions(elem: &Elem) -> Result<()> {
    if elem.scope.extensions.iter().any(|uri| crate::compile::RESERVED.contains(&uri.as_str())) {
        return Err(elem.error("XTSE0085", "a reserved namespace cannot be one for extensions"));
    }
    Ok(())
}

/// The URIs of the prefixes in `exclude-result-prefixes` and
/// `extension-element-prefixes`.
fn prefixes(scope: &Scope, value: &str, code: &str) -> Result<Vec<String>> {
    let mut uris = Vec::new();
    for prefix in value.split_ascii_whitespace() {
        match prefix {
            "#all" if code == "XTSE0808" => uris.extend(scope.namespaces.values().cloned()),
            "#default" => match scope.namespace("") {
                Some(uri) => uris.push(uri.to_owned()),
                None => return Err(error("XTSE0809", "there is no default namespace to exclude")),
            },
            _ => match scope.namespace(prefix) {
                Some(uri) => uris.push(uri.to_owned()),
                None => return Err(error(code, format!("namespace prefix '{prefix}' is not declared"))),
            },
        }
    }
    Ok(uris)
}

/// The static context for the expressions in `scope`.
pub(crate) fn static_context(scope: &Scope, library: &Arc<FunctionLibrary>) -> Result<StaticContext> {
    let mut context = StaticContext::new();
    context.clear_namespaces();
    // Functions like element-available need the default namespace, which
    // is not that of expressions.
    if let Some(uri) = scope.namespaces.get("").filter(|uri| !uri.is_empty()) {
        context.set_default_namespace(uri);
    }
    for (prefix, uri) in &*scope.namespaces {
        if !prefix.is_empty() && !uri.is_empty() && prefix != "xml" {
            context.declare_namespace(prefix, uri)?;
        }
    }
    context.set_default_element_namespace(scope.xpath_namespace.as_deref());
    context.set_base_uri(scope.base.as_deref());
    if let Some(collation) = &scope.collation {
        context.set_default_collation(collation)?;
    }
    context.set_functions(Arc::clone(library));
    context.set_xml_version(scope.xml_version);
    context.set_compatible(scope.is_backwards());
    Ok(context)
}

pub(crate) fn is_limit(error: &Error) -> bool {
    matches!(error.category(), nimloth_xdm::ErrorCategory::Limit)
}

pub(crate) fn document_element(root: &Node) -> Option<Node> {
    if root.kind() == NodeKind::Element {
        return Some(root.clone());
    }
    root.children().find(|n| n.kind() == NodeKind::Element)
}

/// The element that a URI with the fragment identifier `pointer` refers to
/// (§20.1). Attributes with the name `id` count as IDs, as the host may say.
pub(crate) fn fragment(root: &Node, pointer: &str, budget: &WorkBudget) -> Result<Option<Node>> {
    let pointer = uri::percent_decode(pointer);
    let found = match &pointer {
        Some(pointer) => nimloth_xml::find_by_pointer(pointer, root.document(), budget)?,
        None => Err("the fragment identifier is not UTF-8".to_owned()),
    };
    let found = found.map_err(|e| Error::new("XTDE1160", e))?;
    if found.is_some() {
        return Ok(found);
    }
    for node in root.axis(nimloth_xdm::node::Axis::Descendant).filter(|n| n.kind() == NodeKind::Element) {
        budget.spend(1)?;
        if node.attribute(None, "id").is_some_and(|a| Some(a.string_value().as_str()) == pointer.as_deref()) {
            return Ok(Some(node));
        }
    }
    Ok(None)
}

/// Reads the document at an absolute URI, with the errors of `fn:doc`.
pub(crate) fn doc(resources: &Resources, uri: &str, budget: &WorkBudget) -> Result<Node> {
    read_document(resources, uri, budget).map_err(|e| unusable_document(uri, e))
}

/// Reads the document at an absolute URI.
pub(crate) fn read_document(resources: &Resources, uri: &str, budget: &WorkBudget) -> Result<Node> {
    if let Some(document) = resources.document(uri) {
        return Ok(document);
    }
    let options = resources.parse_options().document_uri(uri.to_owned()).line_numbers(true);
    read_document_with(resources, uri, &options, budget)
}

/// The same with other options for parsing.
pub(crate) fn read_document_with(
    resources: &Resources,
    uri: &str,
    options: &ParseOptions,
    budget: &WorkBudget,
) -> Result<Node> {
    if let Some(document) = resources.document(uri) {
        return Ok(document);
    }
    let missing = || Error::new("FODC0002", "there is no such resource, or access is not permitted");
    let bytes = resources.bytes_within(uri, budget)?.ok_or_else(missing)?.map_err(|e| Error::new("FODC0002", e))?;
    Ok(resources.parse(&bytes, options, budget)?.root())
}
