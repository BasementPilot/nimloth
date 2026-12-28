//! From the text of a query and the modules it imports to a [`Program`].
//!
//! All modules are parsed first. Then each gets the variables and functions
//! that it can see, and at last their expressions are compiled. So modules
//! can import each other, and declarations can be in any order.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use nimloth_functions::{
    FunctionContext, FunctionDefinition, FunctionLibrary, FunctionSignature, Resources, decode_text,
};
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{Document, Error, QName, Result, Sequence, Span, WorkBudget, XmlVersion, uri};
use nimloth_xml::OutputParams;
use nimloth_xpath::ast::Expr;
use nimloth_xpath::ast::query::{Import, Module};
use nimloth_xpath::parser::{normalize_line_ends, parse_module};
use nimloth_xpath::static_context::ModuleSource;
use nimloth_xpath::{PreparedContext, StaticContext};

use nimloth_xsd::Schema;

use crate::options::output_params;
use crate::program::{Code, ContextItem, Function, Global, Program, Reference, locate};
use crate::run::Runtime;
use crate::schemas::Schemas;

/// A library module that the host has registered.
#[derive(Clone, Debug)]
pub(crate) struct Registered {
    pub namespace: String,
    /// Its absolute URI or another location that imports name.
    pub location: Option<String>,
    pub text: Arc<str>,
}

/// What compiling needs from the host.
pub(crate) struct Compiler<'a> {
    pub context: &'a StaticContext,
    /// The schema in the static context.
    pub scope: Option<&'a Schema>,
    pub modules: &'a [Registered],
    /// The serialization parameters that the prolog can change.
    pub output: Option<&'a OutputParams>,
    pub resources: &'a Arc<Resources>,
    pub schemas: Schemas<'a>,
    pub budget: &'a WorkBudget,
    pub stack: usize,
    pub units: Vec<Unit>,
    /// The places of modules that were parsed, or are to be.
    pub places: HashMap<Place, usize>,
}

/// Where a module is from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Place {
    Registered(usize),
    Uri(String),
}

/// A parsed module.
pub(crate) struct Unit {
    module: Module,
    source: Arc<ModuleSource>,
    /// The modules that it imports.
    imports: Vec<usize>,
    /// The index of its first variable and function.
    globals: usize,
    functions: usize,
    /// The static context with its functions.
    prepared: Option<PreparedContext>,
    /// The variables that it can see.
    visible: HashMap<QName, usize>,
}

/// What a library module offers.
pub(crate) struct Exports {
    /// The indexes of its variables.
    pub globals: Vec<usize>,
    /// The functions as items.
    pub functions: Vec<(QName, usize, nimloth_xdm::Item)>,
}

impl Compiler<'_> {
    /// Compiles a query with the modules that it imports.
    pub fn query(mut self, text: &str) -> Result<Program> {
        let location = self.context.base_uri().map(Arc::from);
        let source =
            ModuleSource { text: Arc::from(normalize_line_ends(text, self.context.xml_version())), uri: location };
        let unit = self.parse(source)?;
        if let Some((_, namespace)) = &unit.module.library {
            let message = format!("the module '{namespace}' is a library, not a query");
            return Err(Error::new("XPST0003", message));
        }
        self.units.push(unit);
        Ok(self.finish()?.0)
    }

    /// Compiles library modules on their own. `None` if there are none.
    pub fn library(
        mut self,
        namespace: &str,
        locations: &[Arc<str>],
        base: Option<&str>,
    ) -> Result<Option<(Program, Exports)>> {
        let found = self.find(namespace, locations, base)?;
        if found.is_empty() {
            return Ok(None);
        }
        let mut wanted = Vec::new();
        for place in found {
            wanted.push(self.unit(place, namespace)?);
        }
        let (program, units) = self.finish()?;
        let mut exports = Exports { globals: Vec::new(), functions: Vec::new() };
        for unit in wanted.iter().filter_map(|i| units.get(*i)) {
            let variables = unit.module.variables.iter().enumerate();
            exports.globals.extend(variables.filter(|(_, v)| !v.private).map(|(i, _)| unit.globals + i));
            for function in unit.module.functions.iter().filter(|f| !f.private) {
                let arity = function.params.len();
                let item = unit.prepared.as_ref().and_then(|p| p.function_item(&function.name, arity));
                exports.functions.extend(item.map(|item| (function.name.clone(), arity, item)));
            }
        }
        Ok(Some((program, exports)))
    }

    fn parse(&self, source: ModuleSource) -> Result<Unit> {
        let source = Arc::new(source);
        let mut context = self.context.clone();
        context.set_max_stack_bytes(self.stack);
        context.set_module(Some(Arc::clone(&source)));
        if let Some(uri) = &source.uri {
            context.set_base_uri(Some(uri));
        }
        let schemas = |imports: &[Import], base: Option<&str>| {
            Ok(self.schemas.load(imports, base)?.map(|schema| schema.components()))
        };
        let module = parse_module(&source.text, &context, &schemas, self.budget).map_err(|e| locate(e, &source))?;
        Ok(Unit {
            module,
            source,
            imports: Vec::new(),
            globals: 0,
            functions: 0,
            prepared: None,
            visible: HashMap::new(),
        })
    }

    /// The modules for an import. The locations are hints: without a module
    /// there, the registered ones with the namespace count.
    fn find(&self, namespace: &str, locations: &[Arc<str>], base: Option<&str>) -> Result<Vec<Place>> {
        let mut found = Vec::new();
        let mut add = |place: Place| {
            if !found.contains(&place) {
                found.push(place);
            }
        };
        for location in locations {
            let absolute = base.and_then(|base| uri::resolve(base, location)).unwrap_or_else(|| location.to_string());
            let here = |m: &Registered| {
                let own = m.location.as_deref();
                m.namespace == namespace && (own == Some(&**location) || own == Some(absolute.as_str()))
            };
            match self.modules.iter().position(here) {
                Some(index) => add(Place::Registered(index)),
                None if self.resources.bytes(&absolute).is_some_and(|b| b.is_ok()) => add(Place::Uri(absolute)),
                None => {}
            }
        }
        if found.is_empty() {
            let fits = self.modules.iter().enumerate().filter(|(_, m)| m.namespace == namespace);
            found = fits.map(|(index, _)| Place::Registered(index)).collect();
        }
        Ok(found)
    }

    /// The index of the module at a place, which is parsed if it is new.
    fn unit(&mut self, place: Place, namespace: &str) -> Result<usize> {
        if let Some(index) = self.places.get(&place) {
            return Ok(*index);
        }
        self.budget.spend(1)?;
        let version = self.context.xml_version();
        let source = match &place {
            Place::Registered(index) => {
                let module = &self.modules[*index];
                let base = self.context.base_uri();
                let uri = module.location.as_deref().map(|location| match base {
                    Some(base) if !uri::is_absolute(location) => {
                        uri::resolve(base, location).unwrap_or_else(|| location.to_owned())
                    }
                    _ => location.to_owned(),
                });
                ModuleSource { text: Arc::from(normalize_line_ends(&module.text, version)), uri: uri.map(Arc::from) }
            }
            Place::Uri(uri) => {
                let unreadable = |message: String| Error::new("XQST0059", format!("cannot read '{uri}': {message}"));
                let text = match self.resources.string(uri) {
                    // What is decoded already has no encoding any more, whatever it declares.
                    Some(text) => text.to_owned(),
                    None => {
                        let bytes = self.resources.bytes(uri);
                        let bytes = bytes.ok_or_else(|| unreadable("there is no such module".into()))?;
                        decode(&bytes.map_err(unreadable)?, version).map_err(|e| unreadable(e.message().into()))?
                    }
                };
                ModuleSource {
                    text: Arc::from(normalize_line_ends(&text, version)),
                    uri: Some(Arc::from(uri.as_str())),
                }
            }
        };
        let unit = self.parse(source)?;
        let target = unit.module.library.as_ref().map(|(_, uri)| Arc::clone(uri));
        if target.as_deref() != Some(namespace) {
            let message = match target {
                Some(target) => format!("the module has the namespace '{target}', not '{namespace}'"),
                None => format!("there is a query instead of a library module '{namespace}'"),
            };
            return Err(Error::new("XQST0059", message));
        }
        self.places.insert(place, self.units.len());
        self.units.push(unit);
        Ok(self.units.len() - 1)
    }

    /// Parses the imported modules and compiles all.
    fn finish(mut self) -> Result<(Program, Vec<Unit>)> {
        let mut next = 0;
        while next < self.units.len() {
            let unit = &self.units[next];
            let imports = unit.module.imports.clone();
            let base = unit.module.context.base_uri().map(str::to_owned);
            let source = Arc::clone(&unit.source);
            for import in &imports {
                let found = self.find(&import.namespace, &import.locations, base.as_deref())?;
                if found.is_empty() {
                    let mut message = format!("there is no module '{}'", import.namespace);
                    if !import.locations.is_empty() {
                        message = format!("{message} at '{}'", import.locations.join("', '"));
                    }
                    return Err(locate(Error::new("XQST0059", message).with_span(import.span), &source));
                }
                for place in found {
                    let index = self.unit(place, &import.namespace).map_err(|e| match e.span() {
                        None if e.location().is_none() => locate(e.with_span(import.span), &source),
                        _ => e,
                    })?;
                    if index != next && !self.units[next].imports.contains(&index) {
                        self.units[next].imports.push(index);
                    }
                }
            }
            next += 1;
        }
        let (mut globals, mut functions) = (0, 0);
        for unit in &mut self.units {
            (unit.globals, unit.functions) = (globals, functions);
            globals += unit.module.variables.len();
            functions += unit.module.functions.len();
        }
        let host = globals;
        for index in 0..self.units.len() {
            let source = Arc::clone(&self.units[index].source);
            let (prepared, visible) = self.scope_of(index, host).map_err(|e| locate(e, &source))?;
            self.units[index].prepared = Some(prepared);
            self.units[index].visible = visible;
        }
        let mut program = Program::default();
        for (index, unit) in self.units.iter().enumerate() {
            self.compile(unit, index == 0, &mut program).map_err(|e| locate(e, &unit.source))?;
        }
        if let Some(unit) = self.units.first() {
            program.globals.extend(self.context.variables().iter().map(|name| Global {
                name: name.clone(),
                ty: None,
                value: None,
                external: true,
                source: Arc::clone(&unit.source),
                span: Span::default(),
            }));
        }
        program.schemas = self.schemas.loaded.take().into_iter().map(|(_, schema)| schema).collect();
        for warning in program.schemas.iter().flat_map(Schema::warnings) {
            // Modules with other imports have schemas of their own.
            if program.warnings.iter().all(|known| known != warning.message()) {
                program.warnings.push(warning.message().to_owned());
            }
        }
        program.schemas.extend(self.scope.cloned());
        Ok((program, self.units))
    }

    /// The functions and variables that a module can see: its own, and the
    /// public ones of the modules it imports. Those of the host come last, from
    /// the index `host` on.
    fn scope_of(&self, index: usize, host: usize) -> Result<(PreparedContext, HashMap<QName, usize>)> {
        let unit = &self.units[index];
        let mut library: FunctionLibrary = (**unit.module.context.functions()).clone();
        let mut visible = HashMap::new();
        let mut names: HashSet<(QName, usize)> = HashSet::new();
        let schema = unit.module.context.schema();
        let constructs = |name: &QName| schema.and_then(|s| s.type_definition(name)).is_some_and(|ty| ty.is_simple());
        // All modules with an imported namespace count, whoever imports them
        // (§4.12.2).
        let namespace = |i: &usize| self.units[*i].module.library.as_ref().map(|(_, uri)| uri);
        let imported: HashSet<_> = unit.imports.iter().filter_map(namespace).collect();
        let others =
            (0..self.units.len()).filter(|i| *i != index && namespace(i).is_some_and(|n| imported.contains(n)));
        for other in std::iter::once(index).chain(others) {
            let from = &self.units[other];
            for (i, function) in from.module.functions.iter().enumerate() {
                self.budget.spend(1)?;
                if function.private && other != index {
                    continue;
                }
                let arity = function.params.len();
                let host = unit.module.context.functions().lookup(&function.name, arity);
                let twice = || {
                    let message = format!("the function {}#{arity} is there twice", function.name);
                    locate(Error::new("XQST0034", message).with_span(function.span), &from.source)
                };
                if !names.insert((function.name.clone(), arity)) || (arity == 1 && constructs(&function.name)) {
                    return Err(twice());
                }
                match (&function.body, host) {
                    // That of the host stays as it is.
                    (None, Some(_)) => continue,
                    (None, None) => {
                        let message = format!("there is no external function {}#{arity}", function.name);
                        return Err(locate(Error::new("XPST0017", message).with_span(function.span), &from.source));
                    }
                    (Some(_), Some(_)) => return Err(twice()),
                    (Some(_), None) => {}
                }
                library.register(definition(function, from.functions + i))?;
            }
            for (i, variable) in from.module.variables.iter().enumerate() {
                self.budget.spend(1)?;
                if variable.private && other != index {
                    continue;
                }
                if visible.insert(variable.name.clone(), from.globals + i).is_some() {
                    let error = Error::new("XQST0049", format!("the variable ${} is there twice", variable.name));
                    return Err(locate(error.with_span(variable.span), &from.source));
                }
            }
        }
        for (i, name) in self.context.variables().iter().enumerate() {
            visible.entry(name.clone()).or_insert(host + i);
        }
        let mut context = unit.module.context.clone();
        context.set_functions(Arc::new(library));
        Ok((PreparedContext::new(context), visible))
    }

    fn compile(&self, unit: &Unit, is_main: bool, program: &mut Program) -> Result<()> {
        let Some(prepared) = &unit.prepared else { return Ok(()) };
        let code_of = |expr: &Expr, params: &[QName], own: Option<&QName>| -> Result<Code> {
            let known = |name: &QName| params.contains(name) || (unit.visible.contains_key(name) && own != Some(name));
            let expression = prepared.compile_part(expr, &unit.source.text, self.budget, &known)?;
            let reference = |name: &QName| match params.iter().position(|p| p == name) {
                Some(index) => Reference::Parameter(index),
                None => Reference::Global(unit.visible.get(name).copied().unwrap_or(usize::MAX)),
            };
            let variables = expression.external_variables().iter().map(reference).collect();
            Ok(Code { expression, variables })
        };
        let code = |expr: &Expr, params: &[QName]| code_of(expr, params, None);
        for variable in &unit.module.variables {
            // A variable is not in scope in its own expression (§4.16).
            let value = variable.value.as_ref().map(|value| code_of(value, &[], Some(&variable.name))).transpose()?;
            program.globals.push(Global {
                name: variable.name.clone(),
                ty: variable.ty.clone(),
                value,
                external: variable.external,
                source: Arc::clone(&unit.source),
                span: variable.span,
            });
        }
        for function in &unit.module.functions {
            let params: Vec<QName> = function.params.iter().map(|p| p.name.clone()).collect();
            let body = match &function.body {
                Some(body) => code(body, &params)?,
                // Calls go to the function of the host; this one is never
                // called.
                None => Code { expression: prepared.compile("()", self.budget, &|_| false)?, variables: Vec::new() },
            };
            program.functions.push(Function { name: function.name.clone(), result: function.result.clone(), body });
        }
        if let Some(item) = &unit.module.context_item {
            let place = || (item.span, Arc::clone(&unit.source));
            program.context_item.types.extend(item.ty.clone().map(|ty| (ty, place())));
            if is_main {
                let value =
                    item.value.as_ref().map(|value| code(value, &[]).map(|code| (code, place()))).transpose()?;
                let types = std::mem::take(&mut program.context_item.types);
                program.context_item = ContextItem { types, value, external: item.external };
            }
        }
        if is_main {
            program.body = unit.module.body.as_ref().map(|body| code(body, &[])).transpose()?;
            let context = &unit.module.context;
            program.output = output_params(self.output, &unit.module.options, context, self.resources, self.budget)?;
        }
        Ok(())
    }
}

/// The definition of a function for the static context.
fn definition(function: &nimloth_xpath::ast::query::FunctionDeclaration, index: usize) -> FunctionDefinition {
    let params = function.params.iter().map(|p| p.ty.clone().unwrap_or_else(SequenceType::any)).collect();
    let result = function.result.clone().unwrap_or_else(SequenceType::any);
    let signature = FunctionSignature::new(function.name.clone(), params, result);
    let call = move |ctx: &mut dyn FunctionContext, args: &[Sequence]| {
        let host = ctx.host().and_then(|host| host.downcast::<Runtime>().ok());
        let runtime = host.ok_or_else(|| Error::unsupported("a function of a query is called from outside of it"))?;
        runtime.call(index, args)
    };
    FunctionDefinition::of_host(signature, Arc::new(call)).numbered(index).declared()
}

/// The text of a module that is in a file. Without a byte order mark it is in
/// UTF-8, or in the encoding that its version declaration names. It can have
/// the characters of `version` of XML.
///
/// # Errors
///
/// `FOUT1190` and `FOUT1200` if the text is not in that encoding.
pub fn decode(bytes: &[u8], version: XmlVersion) -> Result<String> {
    const MARKS: [&[u8]; 3] = [b"\xEF\xBB\xBF", b"\xFE\xFF", b"\xFF\xFE"];
    let has_mark = MARKS.iter().any(|mark| bytes.starts_with(mark));
    // Names that cannot be names of encodings are an error of the parser.
    let is_name = |name: &String| {
        let mut bytes = name.bytes();
        bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
            && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    let named = declared_encoding(bytes).filter(|name| !has_mark && is_name(name));
    decode_text(bytes, named.as_deref(), version)
}

/// The encoding in the version declaration (§4.1) of a module, whose characters before that are ASCII.
fn declared_encoding(bytes: &[u8]) -> Option<String> {
    let mut rest = bytes;
    let mut word = || {
        rest = after_comments(rest)?;
        let length = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
        let (word, after) = rest.split_at(length);
        // The other thing that can be there is a string.
        if word.is_empty() {
            let (quote, after) = rest.split_first().filter(|(b, _)| matches!(b, b'"' | b'\''))?;
            let length = after.iter().position(|b| b == quote)?;
            let (text, after) = after.split_at(length);
            rest = after.get(1..)?;
            return Some(text.iter().map(|b| char::from(*b)).collect::<String>());
        }
        rest = after;
        Some(word.iter().map(|b| char::from(*b)).collect())
    };
    if word()? != "xquery" {
        return None;
    }
    let mut keyword = word()?;
    if keyword == "version" {
        word()?;
        keyword = word()?;
    }
    if keyword == "encoding" { word() } else { None }
}

/// What follows white space and comments, which can be nested.
fn after_comments(mut bytes: &[u8]) -> Option<&[u8]> {
    let mut depth = 0usize;
    loop {
        (bytes, depth) = match (bytes, depth) {
            ([b'(', b':', rest @ ..], _) => (rest, depth + 1),
            ([b':', b')', rest @ ..], 1..) => (rest, depth - 1),
            ([_, rest @ ..], 1..) | ([b' ' | b'\t' | b'\r' | b'\n', rest @ ..], 0) => (rest, depth),
            ([_, ..], 0) => return Some(bytes),
            ([], _) => return None,
        };
    }
}

/// The documents that the host has registered, for [`Schemas`].
pub(crate) fn schemas<'a>(
    registered: &'a [Document],
    resources: &'a Arc<Resources>,
    budget: &'a WorkBudget,
) -> Schemas<'a> {
    Schemas { registered, resources, budget, loaded: Default::default(), parsed: Default::default() }
}
