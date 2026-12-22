//! Modules and their prologs (XQuery 3.1 §4).

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use nimloth_functions::DecimalFormat;
use nimloth_xdm::chars::collapse_whitespace;
use nimloth_xdm::{Error, QName, Result, SchemaComponents, Span, WorkBudget, XmlVersion, namespaces, uri};

use super::construct::{QUERY_NAMESPACE, RESERVED_NAMESPACES, check_binding};
use super::expr::RESERVED_FUNCTION_NAMES;
use super::names::NameKind;
use super::{LOOKAHEAD, Parser};
use crate::ast::query::{ContextItemDeclaration, FunctionDeclaration, Import, Module, VariableDeclaration};
use crate::lexer::{Lexer, Sym, Tok};
use crate::static_context::{QuerySettings, StaticContext};

/// Loads the schemas that a module imports. Its arguments are the imports
/// and the base URI for their locations.
pub type SchemaLoader<'a> = &'a dyn Fn(&[Import], Option<&str>) -> Result<Option<Arc<dyn SchemaComponents>>>;

/// Parses a module of XQuery. The static context has what the host declares;
/// the prolog changes a copy of it.
///
/// # Errors
///
/// `XPST0003` and the errors of names, types and the prolog.
pub fn parse_module(
    source: &str,
    context: &StaticContext,
    schemas: SchemaLoader<'_>,
    budget: &WorkBudget,
) -> Result<Module> {
    let mut parser = Parser::new(Lexer::of_query(source, context.xml_version()), context, budget);
    parser.query = true;
    parser.lexer.fill(LOOKAHEAD, budget);
    match parser.module(schemas) {
        Ok(mut module) => {
            module.context = parser.context.into_owned();
            Ok(module)
        }
        Err(e) => Err(parser.first_error(e)),
    }
}

/// What the declarations of the first part of a prolog said.
#[derive(Default)]
struct Setters {
    /// The setters that were there, by name.
    seen: Vec<&'static str>,
    prefixes: HashSet<Arc<str>>,
    base_uri: Option<String>,
    collation: Option<(String, Span)>,
    /// The formats by the token of their name.
    formats: Vec<(Option<Tok>, DecimalFormat, Span)>,
    schemas: Vec<Import>,
}

impl Setters {
    /// Notes that a setter is there, which may be so only once.
    fn once(&mut self, name: &'static str, code: &str, span: Span) -> Result<()> {
        if self.seen.contains(&name) {
            return Err(Error::new(code, format!("there are two declarations of the {name}")).with_span(span));
        }
        self.seen.push(name);
        Ok(())
    }

    fn prefix(&mut self, prefix: &str, span: Span) -> Result<()> {
        if !self.prefixes.insert(Arc::from(prefix)) {
            return Err(Error::new("XQST0033", format!("the prefix '{prefix}' is declared twice")).with_span(span));
        }
        Ok(())
    }
}

/// The names of what the second part of a prolog has declared so far.
#[derive(Default)]
struct Declared {
    variables: HashSet<QName>,
    /// With the number of parameters.
    functions: HashSet<(QName, usize)>,
}

impl Parser<'_> {
    fn module(&mut self, schemas: SchemaLoader<'_>) -> Result<Module> {
        self.version()?;
        let mut module = Module {
            library: self.library()?,
            context: self.context.clone().into_owned(),
            imports: Vec::new(),
            variables: Vec::new(),
            functions: Vec::new(),
            context_item: None,
            options: Vec::new(),
            body: None,
        };
        let mut setters = Setters::default();
        if let Some((prefix, _)) = &module.library {
            setters.prefixes.insert(prefix.clone());
        }
        while self.first_declaration(&mut module, &mut setters)? {
            self.expect_sym(Sym::Semicolon)?;
        }
        self.finish_setters(setters, schemas)?;
        let mut declared = Declared::default();
        while self.second_declaration(&mut module, &mut declared)? {
            self.expect_sym(Sym::Semicolon)?;
        }
        if module.library.is_none() {
            module.body = Some(self.expr()?);
        }
        if !matches!(self.peek(), Tok::Eof) {
            return Err(self.unexpected("the end of the module"));
        }
        Ok(module)
    }

    fn keyword_at(&self, offset: usize, keyword: &str) -> bool {
        matches!(self.peek_at(offset), Tok::Name(n) if n == keyword)
    }

    fn string_literal(&mut self) -> Result<String> {
        match self.peek().clone() {
            Tok::String(s) => {
                self.advance();
                Ok(s)
            }
            _ => Err(self.unexpected("a string literal")),
        }
    }

    pub(super) fn uri_literal(&mut self) -> Result<String> {
        Ok(collapse_whitespace(&self.string_literal()?))
    }

    fn ncname(&mut self) -> Result<(Arc<str>, Span)> {
        match self.peek().clone() {
            Tok::Name(n) => Ok((Arc::from(n), self.advance().span)),
            _ => Err(self.unexpected("a name without prefix")),
        }
    }

    /// `VersionDecl`
    fn version(&mut self) -> Result<()> {
        let part = |tok: &Tok| matches!(tok, Tok::Name(n) if n == "version" || n == "encoding");
        if !self.at_keyword("xquery") || !part(self.peek_at(1)) || !matches!(self.peek_at(2), Tok::String(_)) {
            return Ok(());
        }
        self.advance();
        if self.at_keyword("version") {
            self.advance();
            let version = self.string_literal()?;
            if !matches!(version.as_str(), "1.0" | "3.0" | "3.1") {
                let message = format!("there is no XQuery version '{version}'");
                return Err(Error::new("XQST0031", message).with_span(self.last_span()));
            }
        }
        if self.at_keyword("encoding") {
            self.advance();
            let encoding = self.string_literal()?;
            let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
            if !encoding.starts_with(|c: char| c.is_ascii_alphabetic()) || !encoding.chars().all(allowed) {
                let message = format!("'{encoding}' is not the name of an encoding");
                return Err(Error::new("XQST0087", message).with_span(self.last_span()));
            }
        }
        self.expect_sym(Sym::Semicolon).map(|_| ())
    }

    /// `ModuleDecl`
    fn library(&mut self) -> Result<Option<(Arc<str>, Arc<str>)>> {
        if !self.at_keyword("module") || !self.keyword_at(1, "namespace") {
            return Ok(None);
        }
        self.advance();
        self.advance();
        let (prefix, span) = self.ncname()?;
        self.expect_sym(Sym::Eq)?;
        let uri = self.uri_literal()?;
        if uri.is_empty() {
            return Err(Error::new("XQST0088", "a library module needs a namespace").with_span(self.last_span()));
        }
        self.expect_sym(Sym::Semicolon)?;
        self.bind(&prefix, &uri, span)?;
        Ok(Some((prefix, Arc::from(uri))))
    }

    /// Adds a namespace to the static context.
    fn bind(&mut self, prefix: &str, uri: &str, span: Span) -> Result<()> {
        let invalid = || Error::new("XQST0070", "the prefixes 'xml' and 'xmlns' cannot be declared").with_span(span);
        check_binding(Some(prefix), uri).map_err(|e| e.with_span(span))?;
        if prefix == "xml" {
            return Err(invalid());
        }
        if uri.is_empty() {
            self.context.to_mut().remove_namespace(prefix);
            return Ok(());
        }
        self.context.to_mut().declare_namespace(prefix, uri).map_err(|_| invalid())
    }

    /// A declaration of the first part of the prolog: setters, imports and
    /// namespaces. Returns whether there was one.
    fn first_declaration(&mut self, module: &mut Module, setters: &mut Setters) -> Result<bool> {
        self.budget.spend(1)?;
        let span = self.span();
        if self.at_keyword("import") {
            if self.keyword_at(1, "schema") {
                self.advance();
                self.advance();
                return self.schema_import(setters, span).map(|()| true);
            }
            if self.keyword_at(1, "module") {
                self.advance();
                self.advance();
                return self.module_import(module, setters, span).map(|()| true);
            }
            return Ok(false);
        }
        let keyword = match (self.at_keyword("declare"), self.peek_at(1)) {
            (true, Tok::Name(n)) => n.clone(),
            _ => return Ok(false),
        };
        let setter = matches!(
            keyword.as_str(),
            "namespace"
                | "default"
                | "boundary-space"
                | "base-uri"
                | "construction"
                | "ordering"
                | "copy-namespaces"
                | "decimal-format"
        );
        if !setter {
            return Ok(false);
        }
        self.advance();
        self.advance();
        match keyword.as_str() {
            "namespace" => {
                let (prefix, span) = self.ncname()?;
                self.expect_sym(Sym::Eq)?;
                let uri = self.uri_literal()?;
                setters.prefix(&prefix, span)?;
                self.bind(&prefix, &uri, span)?;
            }
            "default" => self.default_declaration(setters, span)?,
            "base-uri" => {
                setters.once("base URI", "XQST0032", span)?;
                setters.base_uri = Some(self.uri_literal()?);
            }
            "decimal-format" => {
                let (name, span) = (self.peek().clone(), self.span());
                if !Self::is_eqname(&name) {
                    return Err(self.unexpected("the name of a decimal format"));
                }
                self.advance();
                self.decimal_format(Some(name), setters, span)?;
            }
            "copy-namespaces" => {
                setters.once("copying of namespaces", "XQST0055", span)?;
                let preserve = self.one_of("preserve", "no-preserve")?;
                self.expect_sym(Sym::Comma)?;
                let inherit = self.one_of("inherit", "no-inherit")?;
                let mut settings = *self.context.settings();
                settings.preserve_namespaces = preserve;
                settings.inherit_namespaces = inherit;
                self.context.to_mut().set_settings(settings);
            }
            "boundary-space" => {
                setters.once("boundary whitespace", "XQST0068", span)?;
                let mut settings = *self.context.settings();
                settings.preserve_space = self.one_of("preserve", "strip")?;
                self.context.to_mut().set_settings(settings);
            }
            "construction" => {
                setters.once("construction mode", "XQST0067", span)?;
                let mut settings = *self.context.settings();
                settings.preserve_types = self.one_of("preserve", "strip")?;
                self.context.to_mut().set_settings(settings);
            }
            _ => {
                setters.once("ordering mode", "XQST0065", span)?;
                self.one_of("ordered", "unordered")?;
            }
        }
        Ok(true)
    }

    /// Whether the first of two keywords is there.
    fn one_of(&mut self, yes: &str, no: &str) -> Result<bool> {
        let found = self.at_keyword(yes);
        if !found && !self.at_keyword(no) {
            return Err(self.unexpected(&format!("'{yes}' or '{no}'")));
        }
        self.advance();
        Ok(found)
    }

    /// The declarations that start with `declare default`.
    fn default_declaration(&mut self, setters: &mut Setters, span: Span) -> Result<()> {
        let (keyword, _) = self.ncname()?;
        match &*keyword {
            "element" | "function" => {
                self.expect_keyword("namespace")?;
                let uri = self.uri_literal()?;
                check_binding(None, &uri).map_err(|e| e.with_span(span))?;
                if &*keyword == "element" {
                    setters.once("default namespace of elements", "XQST0066", span)?;
                    self.context.to_mut().set_default_element_namespace(Some(&uri));
                } else {
                    setters.once("default namespace of functions", "XQST0066", span)?;
                    self.context.to_mut().set_default_function_namespace(Some(&uri));
                }
            }
            "collation" => {
                setters.once("default collation", "XQST0038", span)?;
                setters.collation = Some((self.uri_literal()?, self.last_span()));
            }
            "order" => {
                self.expect_keyword("empty")?;
                setters.once("order of empty sequences", "XQST0069", span)?;
                let mut settings = *self.context.settings();
                settings.empty_greatest = self.one_of("greatest", "least")?;
                self.context.to_mut().set_settings(settings);
            }
            "decimal-format" => self.decimal_format(None, setters, span)?,
            _ => {
                let message = format!("there is no declaration 'declare default {keyword}'");
                return Err(Error::new("XPST0003", message).with_span(self.last_span()));
            }
        }
        Ok(())
    }

    /// The properties of a decimal format.
    fn decimal_format(&mut self, name: Option<Tok>, setters: &mut Setters, span: Span) -> Result<()> {
        let mut format = DecimalFormat::default();
        let mut seen = Vec::new();
        while let Tok::Name(property) = self.peek().clone() {
            let known = [
                "decimal-separator",
                "grouping-separator",
                "infinity",
                "minus-sign",
                "NaN",
                "percent",
                "per-mille",
                "zero-digit",
                "digit",
                "pattern-separator",
                "exponent-separator",
            ];
            if !known.contains(&property.as_str()) {
                return Err(self.unexpected("a property of a decimal format"));
            }
            let span = self.advance().span;
            self.expect_sym(Sym::Eq)?;
            let value = self.string_literal()?;
            let error = |code, message: String| Err(Error::new(code, message).with_span(span));
            if let Err(e) = format.set_property(&property, &value) {
                return error("XQST0097", e.message().to_owned());
            }
            if seen.contains(&property) {
                return error("XQST0114", format!("the property '{property}' is there twice"));
            }
            seen.push(property);
        }
        if let Err(e) = format.check() {
            return Err(Error::new("XQST0098", e.message().to_owned()).with_span(span));
        }
        setters.formats.push((name, format, span));
        Ok(())
    }

    /// `("at" URILiteral ("," URILiteral)*)?`
    fn locations(&mut self) -> Result<Vec<Arc<str>>> {
        let mut locations = Vec::new();
        if self.at_keyword("at") {
            loop {
                self.advance();
                locations.push(Arc::from(self.uri_literal()?));
                if !self.at_sym(Sym::Comma) {
                    break;
                }
            }
        }
        Ok(locations)
    }

    /// The prefix of an import, if there is one.
    fn import_prefix(&mut self) -> Result<Option<(Arc<str>, Span)>> {
        if !self.at_keyword("namespace") {
            return Ok(None);
        }
        self.advance();
        let name = self.ncname()?;
        self.expect_sym(Sym::Eq)?;
        Ok(Some(name))
    }

    fn schema_import(&mut self, setters: &mut Setters, start: Span) -> Result<()> {
        let default = self.at_keyword("default");
        let prefix = if default {
            self.advance();
            self.expect_keyword("element")?;
            self.expect_keyword("namespace")?;
            None
        } else {
            self.import_prefix()?
        };
        let uri = self.uri_literal()?;
        let locations = self.locations()?;
        let span = start.to(self.last_span());
        if let Some((prefix, at)) = &prefix {
            if uri.is_empty() {
                return Err(Error::new("XQST0057", "a prefix needs a namespace").with_span(span));
            }
            setters.prefix(prefix, *at)?;
            self.bind(prefix, &uri, *at)?;
        }
        if default {
            setters.once("default namespace of elements", "XQST0066", span)?;
            check_binding(None, &uri).map_err(|e| e.with_span(span))?;
            self.context.to_mut().set_default_element_namespace(Some(&uri));
        }
        if setters.schemas.iter().any(|s| *s.namespace == *uri) {
            let message = format!("the schema for '{uri}' is imported twice");
            return Err(Error::new("XQST0058", message).with_span(span));
        }
        let prefix = prefix.map(|(p, _)| p);
        setters.schemas.push(Import { prefix, namespace: Arc::from(uri), locations, span });
        Ok(())
    }

    fn module_import(&mut self, module: &mut Module, setters: &mut Setters, start: Span) -> Result<()> {
        let prefix = self.import_prefix()?;
        let uri = self.uri_literal()?;
        let locations = self.locations()?;
        let span = start.to(self.last_span());
        if uri.is_empty() {
            return Err(Error::new("XQST0088", "the namespace of a module must not be empty").with_span(span));
        }
        if let Some((prefix, at)) = &prefix {
            // The prefix of the module itself may be there again.
            let own = module.library.as_ref().is_some_and(|(p, u)| p == prefix && **u == *uri);
            if !own {
                setters.prefix(prefix, *at)?;
            }
            self.bind(prefix, &uri, *at)?;
        }
        if module.imports.iter().any(|i| *i.namespace == *uri) {
            let message = format!("the module '{uri}' is imported twice");
            return Err(Error::new("XQST0047", message).with_span(span));
        }
        let prefix = prefix.map(|(p, _)| p);
        module.imports.push(Import { prefix, namespace: Arc::from(uri), locations, span });
        Ok(())
    }

    /// Applies what depends on the whole first part of the prolog.
    fn finish_setters(&mut self, setters: Setters, schemas: SchemaLoader<'_>) -> Result<()> {
        let mut context = self.context.clone().into_owned();
        if let Some(base) = setters.base_uri {
            let absolute = match context.base_uri() {
                Some(outer) if !uri::is_absolute(&base) => uri::resolve(outer, &base),
                _ => None,
            };
            context.set_base_uri(Some(&absolute.unwrap_or(base)));
        }
        if let Some((collation, span)) = setters.collation {
            let absolute = match context.base_uri() {
                Some(base) if !uri::is_absolute(&collation) => uri::resolve(base, &collation),
                _ => None,
            };
            context
                .set_default_collation(&absolute.unwrap_or(collation))
                .map_err(|e| Error::new("XQST0038", e.message().to_owned()).with_span(span))?;
        }
        if !setters.schemas.is_empty() {
            let schema = schemas(&setters.schemas, context.base_uri())
                .map_err(|e| if e.span().is_some() { e } else { e.with_span(setters.schemas[0].span) })?;
            context.set_schema(schema);
        }
        if !setters.seen.contains(&"construction mode") {
            // The specification leaves the default open. Without a schema
            // there are no types to keep.
            let preserve_types = context.schema().is_some();
            context.set_settings(QuerySettings { preserve_types, ..*context.settings() });
        }
        self.context = Cow::Owned(context);
        let mut names: Vec<Option<QName>> = Vec::new();
        for (token, format, span) in setters.formats {
            let name = match &token {
                Some(token) => Some(self.resolve_name(token, NameKind::None, span)?),
                None => None,
            };
            if names.contains(&name) {
                return Err(Error::new("XQST0111", "there are two decimal formats with this name").with_span(span));
            }
            self.context.to_mut().set_decimal_format(name.clone(), format);
            names.push(name);
        }
        Ok(())
    }

    /// A declaration of the second part of the prolog: variables, functions,
    /// the context item and options.
    fn second_declaration(&mut self, module: &mut Module, declared: &mut Declared) -> Result<bool> {
        self.budget.spend(1)?;
        let start = self.span();
        if !self.at_keyword("declare") {
            return Ok(false);
        }
        let is_declaration = match self.peek_at(1) {
            Tok::Sym(Sym::Percent) => true,
            Tok::Name(n) => matches!(n.as_str(), "variable" | "function" | "context" | "option"),
            _ => false,
        };
        if !is_declaration {
            return Ok(false);
        }
        self.advance();
        if self.at_keyword("option") {
            self.advance();
            return self.option(module).map(|()| true);
        }
        if self.at_keyword("context") {
            self.advance();
            self.expect_keyword("item")?;
            return self.context_item(module, start).map(|()| true);
        }
        let annotations = self.annotations()?;
        let variable = self.at_keyword("variable");
        let visibility: Vec<&(QName, Span)> =
            annotations.iter().filter(|(name, _)| Self::is_visibility(name)).collect();
        if let [_, (_, span), ..] = visibility[..] {
            let code = if variable { "XQST0116" } else { "XQST0106" };
            return Err(Error::new(code, "a declaration is either public or private").with_span(*span));
        }
        let private = visibility.first().is_some_and(|(name, _)| name.local_name() == "private");
        if variable {
            self.advance();
            self.variable(module, declared, (private, start))?;
        } else {
            self.expect_keyword("function")?;
            self.function(module, declared, (private, start))?;
        }
        Ok(true)
    }

    /// Whether an annotation is `%public` or `%private`.
    pub(super) fn is_visibility(name: &QName) -> bool {
        ["public", "private"].iter().any(|n| name.is(Some(QUERY_NAMESPACE), n))
    }

    /// `Annotation*`: their names. Those in reserved namespaces are errors
    /// except `%public` and `%private`; the others have no meaning here.
    pub(super) fn annotations(&mut self) -> Result<Vec<(QName, Span)>> {
        let mut annotations = Vec::new();
        while self.eat_sym(Sym::Percent) {
            let (token, span) = (self.peek().clone(), self.span());
            if !Self::is_eqname(&token) {
                return Err(self.unexpected("the name of an annotation"));
            }
            self.advance();
            let mut name = self.resolve_name(&token, NameKind::None, span)?;
            if matches!(token, Tok::Name(_)) {
                name = QName::new(Some(QUERY_NAMESPACE), name.local_name());
            }
            if !Self::is_visibility(&name) && name.namespace().is_some_and(|n| RESERVED_NAMESPACES.contains(&n)) {
                return Err(Error::new("XQST0045", format!("there is no annotation %{name}")).with_span(span));
            }
            if self.eat_sym(Sym::LParen) {
                loop {
                    if !matches!(self.peek(), Tok::String(_) | Tok::Integer(_) | Tok::Decimal(_) | Tok::Double(_)) {
                        return Err(self.unexpected("a literal"));
                    }
                    self.advance();
                    if !self.eat_sym(Sym::Comma) {
                        break;
                    }
                }
                self.expect_sym(Sym::RParen)?;
            }
            annotations.push((name, span));
        }
        Ok(annotations)
    }

    fn option(&mut self, module: &mut Module) -> Result<()> {
        let (token, span) = (self.peek().clone(), self.span());
        let mut name = self.eqname(NameKind::None)?;
        if matches!(token, Tok::Name(_)) {
            name = QName::new(Some(QUERY_NAMESPACE), name.local_name());
        }
        let value = self.string_literal()?;
        if module.library.is_some() && name.namespace() == Some(namespaces::OUTPUT) {
            let message = "a library module cannot declare how results are serialized";
            return Err(Error::new("XQST0108", message).with_span(span));
        }
        module.options.push((name, value, span));
        Ok(())
    }

    fn context_item(&mut self, module: &mut Module, start: Span) -> Result<()> {
        let ty = if self.eat_keyword_as() { Some(self.item_type()?) } else { None };
        let external = self.at_keyword("external");
        if external {
            self.advance();
        }
        let value = if !external || self.at_sym(Sym::Assign) {
            self.expect_sym(Sym::Assign)?;
            Some(self.expr_single()?)
        } else {
            None
        };
        let span = start.to(self.last_span());
        if module.context_item.is_some() {
            return Err(Error::new("XQST0099", "the context item is declared twice").with_span(span));
        }
        if module.library.is_some() && value.is_some() {
            let message = "a library module cannot set the context item";
            return Err(Error::new("XQST0113", message).with_span(span));
        }
        module.context_item = Some(ContextItemDeclaration { ty, value, external, span });
        Ok(())
    }

    /// Checks that a name is in the namespace of the library module.
    fn own_name(module: &Module, name: &QName, span: Span) -> Result<()> {
        match &module.library {
            Some((_, uri)) if name.namespace() != Some(&**uri) => {
                let message = format!("{name} is not in the namespace of the module");
                Err(Error::new("XQST0048", message).with_span(span))
            }
            _ => Ok(()),
        }
    }

    fn variable(&mut self, module: &mut Module, declared: &mut Declared, (private, start): (bool, Span)) -> Result<()> {
        let name = self.var_name()?;
        let span = start.to(self.last_span());
        Self::own_name(module, &name, span)?;
        let ty = self.type_declaration()?;
        let external = self.at_keyword("external");
        if external {
            self.advance();
        }
        let value = if !external || self.at_sym(Sym::Assign) {
            self.expect_sym(Sym::Assign)?;
            Some(self.expr_single()?)
        } else {
            None
        };
        if !declared.variables.insert(name.clone()) {
            return Err(Error::new("XQST0049", format!("${name} is declared twice")).with_span(span));
        }
        module.variables.push(VariableDeclaration { name, ty, value, external, private, span });
        Ok(())
    }

    fn function(&mut self, module: &mut Module, declared: &mut Declared, (private, start): (bool, Span)) -> Result<()> {
        if let Tok::Name(n) = self.peek() {
            if RESERVED_FUNCTION_NAMES.contains(&n.as_str()) {
                let message = format!("'{n}' cannot be the name of a function");
                return Err(Error::new("XPST0003", message).with_span(self.span()));
            }
        }
        let name = self.eqname(NameKind::Function)?;
        if !self.at_sym(Sym::LParen) {
            return Err(self.unexpected("'('"));
        }
        let span = start.to(self.last_span());
        let error = |code, message: &str| Err(Error::new(code, format!("{name} {message}")).with_span(span));
        match name.namespace() {
            None => return error("XQST0060", "has no namespace"),
            Some(uri) if RESERVED_NAMESPACES.contains(&uri) => return error("XQST0045", "is in a reserved namespace"),
            _ => Self::own_name(module, &name, span)?,
        }
        let params = self.parameters()?;
        let result = if self.eat_keyword_as() { Some(self.sequence_type()?) } else { None };
        let body = if self.at_keyword("external") {
            self.advance();
            None
        } else {
            Some(self.enclosed_expr()?)
        };
        if !declared.functions.insert((name.clone(), params.len())) {
            return error("XQST0034", "is declared twice");
        }
        module.functions.push(FunctionDeclaration { name, params, result, body, private, span });
        Ok(())
    }
}

/// Line ends as XQuery sees them: in XML 1.0 those of §A.2.3.1, in XML 1.1
/// also U+0085, U+2028 and `\r` before U+0085 (§A.2.3.2).
pub fn normalize_line_ends(source: &str, version: XmlVersion) -> Cow<'_, str> {
    let later = version == XmlVersion::V1_1;
    let is_end = |c: char| c == '\r' || later && matches!(c, '\u{85}' | '\u{2028}');
    if !source.contains(is_end) {
        return Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len());
    let mut characters = source.chars().peekable();
    while let Some(c) = characters.next() {
        if c == '\r' {
            // The next character belongs to the same line end.
            let _ = characters.next_if(|c| *c == '\n' || later && *c == '\u{85}');
        }
        out.push(if is_end(c) { '\n' } else { c });
    }
    Cow::Owned(out)
}
