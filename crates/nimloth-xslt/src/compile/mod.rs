//! Compiling stylesheets: the declarations of a package, their precedence
//! and their names. Sequence constructors are in `instructions.rs`,
//! patterns in `pattern.rs`, `xsl:use-package` in `packages.rs`.

mod check;
mod declarations;
mod instructions;
pub(crate) mod packages;
mod pattern;
mod stream;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use nimloth_functions::{FunctionDefinition, FunctionLibrary, FunctionSignature, Resources};
use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::node::construct::Offered;
use nimloth_xdm::stack::StackGuard;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{
    Error, ErrorCategory, Node, Origin, QName, Result, SchemaComponents, Sequence, WorkBudget, XmlVersion, namespaces,
};
use nimloth_xpath::{CompiledExpression, PreparedContext};

pub(crate) use check::check_attributes;

use crate::ir::*;
use crate::loader::{Loader, Module, Top, is_limit, static_context};
use crate::profile::ProfileKind;
use crate::tree::{Elem, Scope, XSL, error, locate_at};

/// A package that stylesheets can use.
#[derive(Clone)]
pub(crate) struct Available {
    pub name: String,
    pub version: String,
    pub element: Node,
}

/// What the packages of a stylesheet have in common while it is compiled.
pub(crate) struct Shared<'a> {
    pub program: Program,
    pub resources: &'a Resources,
    pub parameters: &'a HashMap<QName, Sequence>,
    pub available: &'a [Available],
    /// Finds schemas that are imported by their namespace only.
    pub schemas: &'a [nimloth_xdm::Document],
    pub budget: &'a WorkBudget,
    pub guard: StackGuard,
    /// The base URI of a stylesheet without one.
    pub base: Option<&'a str>,
    pub xml_version: XmlVersion,
    /// Whether `disable-output-escaping` has an effect.
    pub unescaped_output: bool,
    /// Whether it is an error if something is not streamable that is
    /// declared to be.
    pub check_streamability: bool,
    /// Whether the streaming feature is claimed.
    pub streaming: bool,
    /// Whether the lowest version of a package is chosen.
    pub lowest_packages: bool,
    pub warnings: Vec<String>,
    /// The locations of `xsl:import-schema` where there is no schema.
    pub missing_schemas: Vec<String>,
    /// What was compiled so far that asks for the size of the focus.
    pub size: SizeUse,
    /// The packages that are being compiled, by name.
    pub open: Vec<String>,
    /// The packages that were compiled, and the nodes in those that were compiled again.
    pub compiled: HashSet<Node>,
    pub repeated: usize,
    /// The next import precedence.
    pub precedence: usize,
    pub order: usize,
    /// The errors so far, if all are wanted, also those that only count when the expression is evaluated.
    pub problems: Option<Vec<Error>>,
    /// Whether one of them prevents the stylesheet from running.
    pub failed: bool,
}

/// A declaration with its import precedence.
#[derive(Clone)]
struct Declaration {
    elem: Rc<Elem>,
    precedence: usize,
    /// The lowest precedence among the modules that its module imports.
    lowest: usize,
    order: usize,
}

/// A component in the order of precedence. Two declarations of the same
/// precedence are only an error if there is none of a higher one.
struct Winner<T> {
    precedence: usize,
    /// The place of its name among the others.
    order: usize,
    value: T,
    duplicate: Option<Error>,
}

/// Puts a declaration in its place among those of the same name. They come
/// in the order of their precedence.
fn declare<K: std::hash::Hash + Eq, T>(
    map: &mut HashMap<K, Winner<T>>,
    key: K,
    precedence: usize,
    value: T,
    duplicate: impl FnOnce() -> Error,
) {
    let known = map.get(&key).map(|existing| existing.order);
    let order = known.unwrap_or(map.len());
    match map.get_mut(&key) {
        Some(existing) if existing.precedence == precedence => {
            existing.duplicate.get_or_insert_with(duplicate);
        }
        _ => {
            map.insert(key, Winner { precedence, order, value, duplicate: None });
        }
    }
}

/// The winners of a map in the order of their names in the stylesheet, if
/// there are no duplicates.
fn winners<K: std::hash::Hash + Eq, T>(map: HashMap<K, Winner<T>>) -> Result<Vec<(K, T)>> {
    let mut sorted: Vec<(K, Winner<T>)> = map.into_iter().collect();
    sorted.sort_by_key(|(_, winner)| winner.order);
    sorted
        .into_iter()
        .map(|(key, winner)| match winner.duplicate {
            Some(error) => Err(error),
            None => Ok((key, winner.value)),
        })
        .collect()
}

/// What is known about a package while it is compiled.
pub(crate) struct Compiler<'a, 's> {
    shared: &'s mut Shared<'a>,
    index: usize,
    package: Package,
    statics: HashMap<QName, Sequence>,
    /// Aliases of namespaces (§11.1.4): the URI and prefix to use instead.
    aliases: HashMap<String, (Option<String>, String)>,
    /// The namespaces that literal result elements get, by the addresses of their scopes, which are kept with them.
    literal_scopes: HashMap<usize, (Rc<Scope>, Arc<[Offered]>)>,
    /// Whether modes must be declared.
    declared_modes: bool,
    all_modes: Vec<Rule>,
    /// `xsl:original` in the overriding component being compiled.
    original: Option<Original>,
    /// Whether a component or rule in `xsl:override` is being compiled.
    in_override: bool,
    /// Whether the functions of the package are all in its library.
    library_complete: bool,
    schema: Option<Arc<dyn SchemaComponents>>,
    /// Templates called by name, to be checked when all are known.
    calls: Vec<Call>,
    /// Components that the package declares, by kind and symbol.
    own: HashSet<(u8, usize)>,
    /// The symbols of parameters.
    params: HashSet<usize>,
    /// The components that the package overrides, by kind and symbol.
    overridden: HashSet<(u8, usize)>,
    /// The explicit visibility of components and modes.
    declared: HashMap<(u8, QName, usize), Visibility>,
    mode_visibility: HashMap<QName, Visibility>,
}

/// A component that an overriding one replaces.
#[derive(Clone)]
struct Original {
    kind: u8,
    symbol: usize,
    is_abstract: bool,
}

/// A call to be checked against the template.
struct Call {
    symbol: usize,
    params: Vec<QName>,
    compatible: bool,
    name: QName,
    origin: Arc<Origin>,
}

/// The variables of a template, function or other component.
#[derive(Default)]
pub(crate) struct Unit {
    /// The variables in scope with their slots, and whether something refers
    /// to them.
    locals: Vec<(QName, usize, Arc<AtomicBool>)>,
    slots: usize,
    /// The parameters of the innermost `xsl:iterate`, if the instruction is
    /// in its tail position.
    iterate: Option<Vec<QName>>,
    /// Whether the next instruction is in the tail position.
    tail: bool,
    /// Whether the unit overrides a component with `xsl:override`.
    overriding: bool,
    /// Whether the instructions are in a construct that is declared to be
    /// streamable.
    streamable: bool,
    /// The global variable that is declared.
    itself: Option<QName>,
}

/// The reserved namespaces (§5.1.3).
pub(crate) const RESERVED: [&str; 8] = [
    XSL,
    namespaces::FN,
    namespaces::XS,
    namespaces::MATH,
    namespaces::MAP,
    namespaces::ARRAY,
    namespaces::XML,
    "http://www.w3.org/2001/XMLSchema-instance",
];

impl Unit {
    fn declare(&mut self, name: QName) -> usize {
        let slot = self.slots;
        self.slots += 1;
        self.locals.push((name, slot, Arc::default()));
        slot
    }

    fn find(&self, name: &QName) -> Option<usize> {
        self.locals.iter().rev().find(|(n, ..)| n == name).map(|(_, slot, used)| {
            used.store(true, Ordering::Relaxed);
            *slot
        })
    }
}

/// Compiles the package whose outermost element is `element`, and returns
/// its index.
pub(crate) fn compile(shared: &mut Shared<'_>, element: &Node) -> Result<usize> {
    if shared.guard.exhausted() {
        return Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, "packages are nested too deeply"));
    }
    let module = {
        let mut library = crate::functions::static_library(shared.streaming)?;
        if shared.program.extensions.iter().next().is_some() {
            // The names are not those of standard functions.
            let _ = Arc::make_mut(&mut library).extend(&shared.program.extensions);
        }
        // Only for the main package.
        let base = shared.base.take().map(str::to_owned);
        let mut loader = Loader::new(
            shared.resources,
            shared.parameters,
            library,
            shared.budget,
            shared.guard,
            base,
            shared.xml_version,
        );
        let module = loader.load(element)?;
        (module, loader.static_variables())
    };
    let (module, statics) = module;
    let root = Rc::clone(&module.root);
    let explicit = root.is("package");
    let declared_modes = explicit && root.flag("declared-modes").unwrap_or(true);
    let index = shared.program.packages.len();
    if let Some(version) = root.attr("package-version").filter(|v| packages::Version::parse(v).is_none()) {
        return Err(root.error("XTSE0020", format!("'{version}' is not a version")));
    }
    let package = Package {
        explicit,
        templates: HashMap::new(),
        modes: HashMap::new(),
        functions: HashMap::new(),
        variables: HashMap::new(),
        sets: HashMap::new(),
        keys: HashMap::new(),
        accumulators: HashMap::new(),
        outputs: HashMap::new(),
        character_maps: HashMap::new(),
        spaces: Vec::new(),
        formats: HashMap::new(),
        context: ContextItem::default(),
        library: FunctionLibrary::standard(),
        implementations: HashMap::new(),
        schema: None,
        strip_types: false,
        old: root.scope.is_backwards(),
        default_mode: root.scope.default_mode.clone(),
    };
    // Keeps the place; packages that this one uses come after it.
    shared.program.packages.push(package.clone());
    let mut compiler = Compiler {
        shared,
        index,
        package,
        statics,
        aliases: HashMap::new(),
        literal_scopes: HashMap::new(),
        declared_modes,
        all_modes: Vec::new(),
        original: None,
        in_override: false,
        library_complete: false,
        schema: None,
        calls: Vec::new(),
        own: HashSet::new(),
        params: HashSet::new(),
        overridden: HashSet::new(),
        declared: HashMap::new(),
        mode_visibility: HashMap::new(),
    };
    compiler.run(module)?;
    let package = compiler.package;
    if let Some(place) = shared.program.packages.get_mut(index) {
        *place = package;
    }
    Ok(index)
}

/// Adds the position in the stylesheet to the message of an error.
pub(crate) fn locate(error: Error, elem: &Elem) -> Error {
    locate_in(error, elem, None)
}

/// The same for an error in an expression.
pub(crate) fn locate_in(error: Error, elem: &Elem, expression: Option<&str>) -> Error {
    locate_at(error, &elem.node, expression)
}

impl Compiler<'_, '_> {
    /// The declarations of a module and those it includes, after those of
    /// the modules they import (§3.11.3).
    fn flatten(&mut self, module: Module, out: &mut Vec<Declaration>) {
        let lowest = self.shared.precedence;
        let mut own = Vec::new();
        self.walk(module, &mut own, out);
        let precedence = self.shared.precedence;
        self.shared.precedence += 1;
        for elem in own {
            let order = self.shared.order;
            self.shared.order += 1;
            out.push(Declaration { elem, precedence, lowest, order });
        }
    }

    fn walk(&mut self, module: Module, own: &mut Vec<Rc<Elem>>, out: &mut Vec<Declaration>) {
        for top in module.top {
            match top {
                Top::Elem(elem) => own.push(elem),
                Top::Include(module) => self.walk(module, own, out),
                Top::Import(module) => self.flatten(module, out),
            }
        }
    }

    /// The context for compiling the expressions in `scope`.
    fn prepared(&self, scope: &Scope) -> Result<Rc<PreparedContext>> {
        // `xsl:original` is not the same everywhere.
        let shared = self.original.is_none() && self.library_complete;
        if let Some(prepared) = scope.prepared.get().filter(|_| shared) {
            return Ok(Rc::clone(prepared));
        }
        let mut context = static_context(scope, &self.package.library)?;
        for (name, format) in &self.package.formats {
            context.set_decimal_format(name.clone(), format.clone());
        }
        context.set_schema(self.schema.clone());
        let prepared = Rc::new(PreparedContext::new(context));
        if shared {
            let _ = scope.prepared.set(Rc::clone(&prepared));
        }
        Ok(prepared)
    }

    /// Keeps an error if all of them are wanted, so that the compilation can go on.
    fn tolerate(&mut self, error: Error) -> Result<()> {
        match &mut self.shared.problems {
            Some(problems) if !is_limit(&error) => {
                self.shared.failed = true;
                problems.push(error);
                Ok(())
            }
            _ => Err(error),
        }
    }

    /// Where the variable is that a name means.
    fn variable(&self, scope: Option<&Scope>, unit: &Unit, name: &QName) -> Option<VarRef> {
        if let Some(slot) = unit.find(name) {
            return Some(VarRef::Local(slot));
        }
        if name.is(Some(XSL), "original") {
            let original = self.original.as_ref().filter(|o| o.kind == packages::VARIABLE && !o.is_abstract);
            return original.map(|o| VarRef::Global(o.symbol));
        }
        let name = match scope.and_then(|scope| scope.variables.as_ref()?.get(name)) {
            Some(meant) => meant.as_ref()?,
            None => name,
        };
        if unit.itself.as_ref() == Some(name) {
            return None;
        }
        match self.package.variables.get(name) {
            Some((symbol, visibility)) if *visibility != Visibility::Hidden => Some(VarRef::Global(*symbol)),
            _ => None,
        }
    }

    /// Compiles an expression in an attribute of `elem`.
    fn expression(&mut self, elem: &Elem, unit: &Unit, source: &str) -> Result<Xp> {
        let prepared = self.prepared(&elem.scope)?;
        let budget = self.shared.budget;
        let compiled = prepared.compile(source, budget, &|name| self.variable(Some(&elem.scope), unit, name).is_some());
        self.placed(elem, unit, source, compiled.map_err(|e| self.not_abstract(e)))
    }

    /// `XTSE3075` if an expression refers to an abstract `xsl:original`.
    fn not_abstract(&self, error: Error) -> Error {
        let unknown = error.is("XPST0008") || error.is("XPST0017");
        if unknown && error.message().contains("original") && self.original.as_ref().is_some_and(|o| o.is_abstract) {
            return Error::new("XTSE3075", "xsl:original is an abstract component");
        }
        error
    }

    /// The symbol of `xsl:original` outside of expressions.
    fn original_symbol(&self, elem: &Elem, kind: u8) -> Result<Option<usize>> {
        match self.original.as_ref().filter(|o| o.kind == kind) {
            Some(o) if o.is_abstract => Err(elem.error("XTSE3075", "xsl:original is an abstract component")),
            original => Ok(original.map(|o| o.symbol)),
        }
    }

    /// Finds the variables of a compiled expression.
    fn placed(&mut self, elem: &Elem, unit: &Unit, source: &str, compiled: Result<CompiledExpression>) -> Result<Xp> {
        match compiled {
            Ok(compiled) => {
                let variables = compiled
                    .external_variables()
                    .iter()
                    .map(|name| {
                        self.variable(Some(&elem.scope), unit, name).ok_or_else(|| {
                            error("XPST0008", format!("the variable ${} is not declared", name.lexical()))
                        })
                    })
                    .collect::<Result<_>>()?;
                self.shared.size.here |= compiled.reads_size();
                compiled.set_origin(self.origin(elem));
                let compiled = Arc::new(compiled);
                let key = (ProfileKind::Expression, Arc::as_ptr(&compiled) as usize);
                self.shared.program.places.add(
                    key,
                    compiled.shared_source(),
                    elem.module().as_deref(),
                    elem.node.line(),
                );
                Ok(Xp::Expression(compiled, variables, self.index))
            }
            Err(e) if self.is_deferred(elem, &e, source) => {
                let e = if e.is("XPST0017") { Error::new("XTDE1425", e.message()) } else { e };
                let e = locate_in(e, elem, Some(source));
                if let Some(problems) = &mut self.shared.problems {
                    problems.push(e.clone());
                }
                Ok(Xp::Failure(e))
            }
            Err(e) => {
                let e = locate_in(e, elem, Some(source));
                self.tolerate(e.clone()).map(|()| Xp::Failure(e))
            }
        }
    }

    /// Type errors only count if the expression is evaluated; with the
    /// rules of XSLT 1.0 that is also true for unknown functions (§10.4).
    fn is_deferred(&self, elem: &Elem, error: &Error, source: &str) -> bool {
        (error.category() == ErrorCategory::Type && !error.is("XPTY0019"))
            || error.category() == ErrorCategory::Dynamic && !error.is("XPDY0130")
            || error.is("XPST0017") && elem.scope.is_backwards() && !names_standard_function(elem, error, source)
    }

    /// A required attribute with an expression.
    fn required(&mut self, elem: &Elem, unit: &Unit, name: &str) -> Result<Xp> {
        let source = elem.required(name)?.to_owned();
        self.expression(elem, unit, &source)
    }

    fn optional(&mut self, elem: &Elem, unit: &Unit, name: &str) -> Result<Option<Xp>> {
        elem.attr(name).map(|source| self.expression(elem, unit, source)).transpose()
    }

    /// Compiles an attribute value template.
    fn avt(&mut self, elem: &Elem, unit: &Unit, value: &str) -> Result<Avt> {
        if crate::avt::is_fixed(value) {
            return Ok(Avt::Fixed(Arc::from(value)));
        }
        let first = elem.scope.is_backwards();
        let mut parts = Vec::new();
        for part in crate::avt::parse(value).map_err(|e| locate(e, elem))? {
            match part {
                crate::avt::Part::Text(text) => parts.push(AvtPart::Text(Arc::from(text))),
                crate::avt::Part::Expression(source) if crate::avt::is_blank(&source) => {}
                crate::avt::Part::Expression(source) => {
                    parts.push(AvtPart::Expression(self.expression(elem, unit, &source)?, first));
                }
            }
        }
        Ok(match parts.as_slice() {
            [] => Avt::Fixed(Arc::from("")),
            [AvtPart::Text(text)] => Avt::Fixed(Arc::clone(text)),
            _ => Avt::Parts(parts),
        })
    }

    fn optional_avt(&mut self, elem: &Elem, unit: &Unit, name: &str) -> Result<Option<Avt>> {
        elem.attr(name).map(|value| self.avt(elem, unit, value)).transpose()
    }

    /// The type in an `as` attribute.
    fn sequence_type(&self, elem: &Elem) -> Result<Option<SequenceType>> {
        elem.attr("as").map(|ty| self.parse_type(elem, ty)).transpose()
    }

    fn parse_type(&self, elem: &Elem, ty: &str) -> Result<SequenceType> {
        self.prepared(&elem.scope)?.parse_sequence_type(ty).map_err(|e| locate(e, elem))
    }

    fn base(&self, elem: &Elem) -> Option<Arc<str>> {
        elem.scope.base.as_deref().map(Arc::from)
    }

    /// `validation` and `type` (§25.4).
    fn validate(&mut self, elem: &Elem, default: Validation) -> Result<Validate> {
        let get = |name: &str| {
            let namespace = if elem.xsl().is_some() { None } else { Some(XSL) };
            elem.attributes.iter().find(|(n, _)| n.is(namespace, name)).map(|(_, v)| v.trim_matches(is_xml_whitespace))
        };
        let how = match (get("validation"), get("type")) {
            (Some(_), Some(_)) => {
                return Err(elem.error("XTSE1505", "either the attribute 'type' or 'validation' can be there"));
            }
            (None, Some(name)) => {
                let name = self.type_name(elem, name)?;
                let ty = self.prepared(&elem.scope)?.context().schema_type(&name);
                let ty = ty.ok_or_else(|| {
                    elem.error("XTSE1520", format!("there is no type '{}' in the schema", name.lexical()))
                })?;
                if elem.is("attribute") && !ty.is_simple() {
                    return Err(elem.error("XTSE1530", "the type of an attribute must be simple"));
                }
                Validation::Type(ty)
            }
            (Some("strict"), _) => Validation::Strict,
            (Some("lax"), _) => Validation::Lax,
            (Some("preserve"), _) => Validation::Preserve,
            (Some("strip"), _) => Validation::Strip,
            (Some(other), _) => {
                return Err(elem.error("XTSE0020", format!("'{other}' is not a kind of validation")));
            }
            (None, None) => {
                if elem.scope.preserve {
                    Validation::Preserve
                } else {
                    default
                }
            }
        };
        Ok(Validate { how, schema: self.package.schema.clone() })
    }

    /// The name of a type, where the default namespace is that of elements
    /// in expressions.
    fn type_name(&self, elem: &Elem, name: &str) -> Result<QName> {
        if name.contains(':') || name.contains('{') {
            return elem.name_or(name, "XTSE1520");
        }
        let name = elem.name_or(name, "XTSE1520")?;
        Ok(QName::new(elem.scope.xpath_namespace.as_deref(), name.local_name()))
    }

    /// Checks a name that a stylesheet declares (§5.1.3).
    fn declared_name(&self, elem: &Elem, value: &str) -> Result<QName> {
        let name = elem.qname(value)?;
        if name.namespace().is_some_and(|n| RESERVED.contains(&n))
            && !(elem.is("template") && name.is(Some(XSL), "initial-template"))
        {
            return Err(elem.error("XTSE0080", format!("the namespace of '{}' is reserved", name.lexical())));
        }
        Ok(name)
    }

    /// The functions that expressions in this package can call.
    fn build_library(&mut self) -> Result<()> {
        let mut library = crate::functions::library(self.index, self.shared.streaming)?;
        let mut functions: BTreeMap<String, (QName, usize, usize, bool)> = BTreeMap::new();
        for ((name, arity), (symbol, visibility)) in &self.package.functions {
            if *visibility != Visibility::Hidden {
                functions.insert(
                    format!("{}#{arity}", name.eqname()),
                    (name.clone(), *arity, *symbol, *visibility != Visibility::Abstract),
                );
            }
        }
        for (name, _, symbol, found) in functions.into_values() {
            let Some(signature) = self.signature(symbol) else { continue };
            if library.contains_name(&name) && library.lookup(&name, signature.0.len()).is_some() {
                continue;
            }
            let definition = function_definition(name, signature, symbol, self.index);
            library.register(if found { definition } else { definition.never_found() })?;
        }
        // A function of the stylesheet takes precedence over one of the host (§10.3.1). Where
        // `override-extension-function` says otherwise, it is not among those above.
        let _ = library.extend(&self.shared.program.extensions);
        self.package.library = Arc::new(library);
        Ok(())
    }

    /// The library for a function in `xsl:override`, which can call the one that it replaces.
    fn with_original(&mut self, complete: &FunctionLibrary, original: usize, name: QName) -> Result<()> {
        let Some(signature) = self.signature(original) else { return Ok(()) };
        let mut library = complete.clone();
        // `fn:function-name` gives the name of the function that was overridden (§3.5.3.4).
        let known_as = QName::with_prefix(Some("xsl"), Some(XSL), "original");
        library.register_as(known_as, function_definition(name, signature, original, self.index).never_found())?;
        self.package.library = Arc::new(library);
        Ok(())
    }

    fn signature(&self, symbol: usize) -> Option<(Vec<SequenceType>, SequenceType)> {
        let index = *self.shared.program.function_symbols.get(symbol)?;
        let function = self.shared.program.functions.get(index)?;
        Some((function.params.clone(), function.ty.clone().unwrap_or_else(SequenceType::any)))
    }
}

/// Whether an error for an unknown function is about the namespace of the standard functions, which are the same
/// everywhere (§3.9.1).
fn names_standard_function(elem: &Elem, error: &Error, source: &str) -> bool {
    let Some(text) = error.span().and_then(|span| source.get(span.start..)) else { return false };
    if let Some(rest) = text.strip_prefix("Q{") {
        return rest.split('}').next().is_some_and(|uri| uri.trim() == namespaces::FN);
    }
    let is_name = |c: char| c == ':' || c == '.' || nimloth_xdm::chars::is_ncname(&format!("a{c}"));
    let name = text.split(|c| !is_name(c)).next().unwrap_or_default();
    match name.split_once(':') {
        Some((prefix, _)) => elem.scope.namespace(prefix) == Some(namespaces::FN),
        None => !name.is_empty(),
    }
}

fn function_definition(
    name: QName,
    (params, ty): (Vec<SequenceType>, SequenceType),
    symbol: usize,
    package: usize,
) -> FunctionDefinition {
    let signature = FunctionSignature::new(name, params, ty);
    // Declarations that override it in other packages do not count for
    // dynamic references (§3.5.3.6).
    let found = FunctionDefinition::of_host(
        signature.clone(),
        Arc::new(move |context, args| crate::run::runtime(context)?.call_found(symbol, package, args)),
    )
    .declared();
    FunctionDefinition::of_host(
        signature,
        Arc::new(move |context, args| crate::run::runtime(context)?.call_function(symbol, args)),
    )
    .declared()
    .when_looked_up(found)
}
