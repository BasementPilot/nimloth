//! The declarations of a package (§3.5 to §3.7).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::DecimalFormat;
use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::types::{Occurrence, SequenceType};
use nimloth_xdm::{Document, Error, NodeKind, Origin, QName, Result, namespaces, uri};
use nimloth_xsd::Schema;

use super::check::check;
use super::packages::Override;
use super::pattern::{alternatives, share, typed};
use super::stream::Analysis;
use super::{Compiler, Declaration, Unit, Winner, declare, winners};
use crate::ir::*;
use crate::loader::{Module, Top, is_limit, read_document};
use crate::profile::ProfileKind;
use crate::run::candidates::RuleList;
use crate::tree::{Child, Elem, Scope, XSL, error, locate_at};

/// The declarations that stay after the names are resolved.
#[derive(Default)]
pub(super) struct Bodies {
    /// Templates with their symbol, if they have a name.
    templates: Vec<(Declaration, Option<usize>)>,
    variables: Vec<(Rc<Elem>, usize)>,
    functions: Vec<(Rc<Elem>, usize)>,
    sets: Vec<(Vec<Rc<Elem>>, usize)>,
}

impl Compiler<'_, '_> {
    /// Compiles all declarations.
    pub(super) fn run(&mut self, module: Module) -> Result<()> {
        let root = Rc::clone(&module.root);
        check(&root)?;
        let mut all = Vec::new();
        // The precedence of this package is higher than that of the
        // packages it uses, which are compiled first.
        self.input_types(&module)?;
        let used = self.use_packages(&module)?;
        let default_modes = with_default_mode(&module);
        self.flatten(module, &mut all);
        self.package_syntax(&root, &all)?;
        let declarations = self.known(all)?;
        self.schemas(&declarations)?;
        self.aliases(&declarations)?;
        self.formats(&declarations)?;
        self.spaces(&declarations)?;
        self.character_maps(&declarations)?;
        let expose: Vec<Rc<Elem>> = named(&declarations, "expose");
        let mut bodies = Bodies::default();
        let overrides = self.accept(&used)?;
        self.modes(&declarations)?;
        for elem in default_modes {
            if elem
                .scope
                .default_mode
                .as_ref()
                .and_then(|n| n.namespace())
                .is_some_and(|n| super::RESERVED.contains(&n))
            {
                return Err(elem.error("XTSE0080", "the namespace of the default mode is reserved"));
            }
            // It is a reference to the mode, whether it is used or not (§3.5.4.1).
            if self.declared_modes {
                self.mode(&elem, elem.scope.default_mode.clone())?;
            }
        }
        self.names(&declarations, &mut bodies)?;
        if !expose.is_empty() && !self.declared_modes {
            // It also applies to modes that only exist because of their rules.
            for d in declarations.iter().filter(|d| d.elem.is("template")) {
                for token in d.elem.attr("mode").unwrap_or_default().split_ascii_whitespace() {
                    let name = if token.starts_with('#') { None } else { self.declared_name(&d.elem, token).ok() };
                    if name.is_some() && !self.package.modes.contains_key(&name) {
                        self.new_mode(name);
                    }
                }
            }
        }
        self.expose(&expose)?;
        self.declare_overrides(&overrides)?;
        self.build_library()?;
        self.function_signatures(&bodies)?;
        self.build_library()?;
        self.library_complete = true;
        self.key_names(&declarations)?;
        self.accumulator_names(&declarations)?;
        self.outputs(&declarations)?;
        self.context_item(&declarations)?;
        self.mode_accumulators(&declarations)?;
        self.bodies(&bodies)?;
        // Transformations can always start with these.
        for name in [None, self.package.default_mode.clone()] {
            if !self.package.modes.contains_key(&name) {
                self.new_mode(name);
            }
        }
        self.keys(&declarations)?;
        self.accumulators(&declarations)?;
        if self.shared.failed {
            // What follows would only be about the consequences.
            return Ok(());
        }
        self.compile_overrides(&overrides)?;
        self.finish()?;
        if self.shared.check_streamability || self.shared.program.streams {
            match self.streamability(&declarations, &bodies, &overrides) {
                Err(e) if self.shared.check_streamability || crate::loader::is_limit(&e) => return Err(e),
                // Then the documents are read into memory.
                Err(_) => self.shared.program.not_streamable = true,
                Ok(()) => {}
            }
        }
        Ok(())
    }

    /// Checks that everything is streamable that is declared to be (§19).
    fn streamability(&mut self, declarations: &[Declaration], bodies: &Bodies, overrides: &[Override]) -> Result<()> {
        use super::packages::{FUNCTION, MODE, TEMPLATE, VARIABLE};
        let mut analysis = Analysis::new(self);
        for (elem, symbol) in &bodies.variables {
            analysis.note_global(elem, *symbol)?;
        }
        for (elem, _) in &bodies.variables {
            analysis.declaration(elem)?;
        }
        for d in declarations {
            match d.elem.xsl() {
                Some("key") => analysis.declaration(&d.elem)?,
                Some("accumulator") => analysis.accumulator(&d.elem)?,
                _ => {}
            }
        }
        for (elem, _) in &bodies.functions {
            analysis.function(elem)?;
        }
        for (elems, _) in &bodies.sets {
            analysis.attribute_set(elems)?;
        }
        for (d, _) in &bodies.templates {
            analysis.template_rule(&d.elem, None)?;
        }
        for o in overrides {
            let original = (o.kind != MODE).then(|| o.original());
            analysis.in_override(original)?;
            match o.kind {
                MODE => analysis.template_rule(&o.elem, Some(&o.modes))?,
                TEMPLATE => analysis.template_rule(&o.elem, None)?,
                VARIABLE => analysis.declaration(&o.elem)?,
                FUNCTION => analysis.function(&o.elem)?,
                _ => analysis.attribute_set(std::slice::from_ref(&o.elem))?,
            }
            analysis.in_override(None)?;
        }
        Ok(())
    }

    /// The elements that are declarations of XSLT.
    fn known(&self, all: Vec<Declaration>) -> Result<Vec<Declaration>> {
        let mut out = Vec::with_capacity(all.len());
        for d in all {
            let Some(name) = d.elem.xsl() else { continue };
            match crate::syntax::find(name) {
                Some(syntax) if syntax.is_declaration() || name == "expose" => {
                    check(&d.elem)?;
                    out.push(d);
                }
                // Elements that this version does not permit here are ignored.
                _ if d.elem.scope.is_forwards() => {}
                _ => return Err(d.elem.error("XTSE0010", "is not permitted at the top level")),
            }
        }
        Ok(out)
    }

    fn package_syntax(&self, root: &Elem, all: &[Declaration]) -> Result<()> {
        if !root.is("package") && all.iter().any(|d| d.elem.is("expose")) {
            return Err(root.error("XTSE0010", "xsl:expose is only permitted in xsl:package"));
        }
        Ok(())
    }

    /// `input-type-annotations` (§4.4.1)
    fn input_types(&mut self, module: &Module) -> Result<()> {
        // The value of the whole package.
        let mut known = match module.root.attr("input-type-annotations").map(str::trim) {
            Some("strip") => Some(true),
            Some("preserve") => Some(false),
            _ => None,
        };
        let fixed = module.root.is("package");
        let mut pending = vec![module];
        while let Some(module) = pending.pop() {
            let found = match module.root.attr("input-type-annotations").map(str::trim) {
                Some("strip") => Some(true),
                Some("preserve") => Some(false),
                _ => None,
            };
            if found.is_some() && found != known {
                if known.is_some() || fixed {
                    let message = "not the same input-type-annotations as another module or the package";
                    return Err(module.root.error("XTSE0265", message));
                }
                known = found;
            }
            pending.extend(module.top.iter().filter_map(|t| match t {
                Top::Include(m) | Top::Import(m) => Some(m),
                _ => None,
            }));
        }
        self.package.strip_types = known == Some(true);
        Ok(())
    }

    /// `xsl:import-schema` (§3.15)
    fn schemas(&mut self, declarations: &[Declaration]) -> Result<()> {
        let mut builder = Schema::builder();
        let mut any = false;
        // Only the declarations with the highest precedence count for a namespace.
        let mut precedences: HashMap<Option<String>, usize> = HashMap::new();
        let mut inlines_seen = HashSet::new();
        // Where the mistake is, if there is no choice.
        let mut imports = declarations.iter().filter(|d| d.elem.is("import-schema"));
        let only = imports.next().map(|d| &d.elem).filter(|_| imports.next().is_none());
        for d in declarations.iter().rev().filter(|d| d.elem.is("import-schema")) {
            let elem = &d.elem;
            let mut counts =
                |namespace: Option<String>| *precedences.entry(namespace).or_insert(d.precedence) == d.precedence;
            let namespace = elem.attr("namespace").map(str::trim);
            let location = elem.attr("schema-location").map(str::trim);
            if namespace == Some("") {
                return Err(elem.error("XTSE0020", "the namespace is empty"));
            }
            let mut inlines = elem.node.children().filter(|c| c.kind() == NodeKind::Element);
            let inline = inlines.next();
            if inlines.next().is_some() {
                return Err(elem.error("XTSE0010", "there can only be one xs:schema"));
            }
            if let Some(inline) = inline {
                if !inline.name().is_some_and(|n| n.is(Some(namespaces::XS), "schema")) {
                    return Err(elem.error("XTSE0010", "only xs:schema is permitted here"));
                }
                if location.is_some() {
                    return Err(elem.error("XTSE0215", "there is both a schema and the attribute 'schema-location'"));
                }
                let target = inline.attribute(None, "targetNamespace").map(|a| a.string_value());
                if namespace.is_some() && target.as_deref() != namespace {
                    return Err(elem.error("XTSE0215", "the schema has another target namespace"));
                }
                // The same schema in several modules is no conflict.
                if counts(target) && inlines_seen.insert(nimloth_xml::serialize_node(&inline)) {
                    builder = builder.schema(&document_of(&inline)?);
                    any = true;
                }
                continue;
            }
            if !counts(namespace.map(str::to_owned)) {
                continue;
            }
            match self.schema_document(elem, namespace, location)? {
                Some(document) => builder = builder.schema(&document),
                // The built-in types are always there.
                None if namespace == Some(namespaces::XS) => {}
                // References to components of the namespace are errors, not
                // the declaration itself.
                None => {
                    if let Some(document) = nimloth_xsd::known_schema(namespace.unwrap_or_default())? {
                        builder = builder.fallback(&document);
                        any = true;
                        continue;
                    }
                    if let Some(location) = location {
                        let message = format!("there is no schema at {location}");
                        self.shared.warnings.push(elem.error("XTSE0220", &message).message().to_owned());
                        self.shared.missing_schemas.push(location.to_owned());
                    }
                    continue;
                }
            }
            any = true;
        }
        if !any {
            return Ok(());
        }
        for document in self.shared.schemas {
            builder = builder.available(document);
        }
        let resources = self.shared.resources.clone();
        let schema = builder
            .resolver(move |uri| {
                let budget = nimloth_xdm::WorkBudget::unlimited();
                resources.bytes(uri).map(|_| ())?;
                Some(read_document(&resources, uri, &budget).map(|n| n.document().clone()))
            })
            .build()
            .map_err(|e| match only {
                _ if is_limit(&e) => e,
                Some(elem) => elem.error("XTSE0220", e.message()).with_cause(e),
                None => error("XTSE0220", e.message()).with_cause(e),
            })?;
        self.shared.warnings.extend(schema.warnings().iter().map(|warning| warning.message().to_owned()));
        self.schema = Some(schema.components());
        self.package.schema = Some(schema);
        Ok(())
    }

    fn schema_document(
        &self,
        elem: &Elem,
        namespace: Option<&str>,
        location: Option<&str>,
    ) -> Result<Option<Document>> {
        let target = |document: &Document| {
            let root = crate::loader::document_element(&document.root());
            root.and_then(|r| r.attribute(None, "targetNamespace")).map(|a| a.string_value())
        };
        let mut unusable = None;
        for hint in location.unwrap_or_default().split_ascii_whitespace() {
            let absolute = match &elem.scope.base {
                Some(base) => uri::resolve(base, hint).unwrap_or_else(|| hint.to_owned()),
                None => hint.to_owned(),
            };
            match read_document(self.shared.resources, &absolute, self.shared.budget) {
                Ok(node) => {
                    let document = node.document().clone();
                    if target(&document).as_deref() != namespace {
                        // The location is only a hint.
                        let others = &self.shared.schemas;
                        if let Some(other) = others.iter().find(|d| target(d).as_deref() == namespace) {
                            return Ok(Some(other.clone()));
                        }
                        return Err(elem.error("XTSE0220", format!("the schema {hint} has another target namespace")));
                    }
                    return Ok(Some(document));
                }
                Err(e) if is_limit(&e) => return Err(e),
                // The document may be missing, but it has to be one of XML (XSD 1.1 Part 1 §4.2.6.2, src-import).
                Err(e) if !e.is("FODC0002") => {
                    let message = format!("cannot read the schema {hint}: {}", e.message());
                    unusable.get_or_insert_with(|| elem.error("XTSE0220", message).with_cause(e));
                }
                Err(_) => {}
            }
        }
        let found = self.shared.schemas.iter().find(|d| target(d).as_deref() == namespace).cloned();
        match unusable {
            Some(error) if found.is_none() && !is_known(namespace) => Err(error),
            _ => Ok(found),
        }
    }

    /// `xsl:namespace-alias` (§11.1.4)
    fn aliases(&mut self, declarations: &[Declaration]) -> Result<()> {
        let mut map: HashMap<String, Winner<(Option<String>, String)>> = HashMap::new();
        for d in declarations.iter().filter(|d| d.elem.is("namespace-alias")) {
            let elem = &d.elem;
            let side = |name: &str| -> Result<(Option<String>, String)> {
                let prefix = elem.required(name)?.trim_matches(is_xml_whitespace);
                if prefix == "#default" {
                    return Ok((None, elem.scope.namespace("").unwrap_or_default().to_owned()));
                }
                let uri = elem
                    .scope
                    .namespace(prefix)
                    .ok_or_else(|| elem.error("XTSE0812", format!("namespace prefix '{prefix}' is not declared")))?;
                Ok((Some(prefix.to_owned()), uri.to_owned()))
            };
            let (_, from) = side("stylesheet-prefix")?;
            let to = side("result-prefix")?;
            if let Some(existing) = map.get(&from) {
                if existing.precedence == d.precedence && existing.value.1 == to.1 {
                    continue;
                }
            }
            declare(&mut map, from, d.precedence, to, || {
                elem.error("XTSE0810", "there are several aliases of this namespace")
            });
        }
        self.aliases = winners(map)?.into_iter().collect();
        Ok(())
    }

    /// `xsl:decimal-format` (§5.4)
    fn formats(&mut self, declarations: &[Declaration]) -> Result<()> {
        type Key = (Option<QName>, String);
        let mut properties: HashMap<Key, Winner<(String, Arc<Origin>)>> = HashMap::new();
        let mut names: HashMap<Option<QName>, Arc<Origin>> = HashMap::new();
        for d in declarations.iter().filter(|d| d.elem.is("decimal-format")) {
            let elem = &d.elem;
            let name = elem.attr("name").map(|n| self.declared_name(elem, n)).transpose()?;
            let origin = Arc::new(elem.origin());
            names.insert(name.clone(), Arc::clone(&origin));
            let syntax = crate::syntax::find("decimal-format");
            let known = |name: &str| syntax.is_some_and(|s| s.attributes().any(|a| a.name == name));
            for (property, value) in elem.attributes.iter().filter(|(n, _)| n.namespace().is_none()) {
                let property = property.local_name();
                if property == "name" || crate::syntax::STANDARD.contains(&property) {
                    continue;
                }
                if elem.scope.is_forwards() && !known(property) {
                    continue;
                }
                let key = (name.clone(), property.to_owned());
                if properties.get(&key).is_some_and(|w| w.precedence == d.precedence && w.value.0 == *value) {
                    continue;
                }
                declare(&mut properties, key, d.precedence, (value.clone(), Arc::clone(&origin)), || {
                    elem.error("XTSE1290", format!("there are several values of '{property}'"))
                });
            }
        }
        let mut formats: HashMap<Option<QName>, DecimalFormat> =
            names.keys().map(|n| (n.clone(), DecimalFormat::default())).collect();
        for ((name, property), (value, origin)) in winners(properties)? {
            let error =
                |code: &str, message: &str| error(code, format!("xsl:decimal-format: {message}")).with_origin(&origin);
            let format = formats.entry(name).or_default();
            let single = !matches!(property.as_str(), "infinity" | "NaN");
            if single && value.chars().count() != 1 {
                return Err(error("XTSE0020", &format!("'{value}' is not a single character ({property})")));
            }
            let code = if property == "zero-digit" { "XTSE1295" } else { "XTSE0020" };
            format.set_property(&property, &value).map_err(|e| error(code, e.message()))?;
        }
        let mut sorted: Vec<_> = formats.iter().collect();
        sorted.sort_by_cached_key(|(name, _)| name.as_ref().map(QName::eqname));
        for (name, format) in sorted {
            format.check().map_err(|e| {
                let error = error("XTSE1300", e.message());
                names.get(name).map_or(error.clone(), |origin| error.with_origin(origin))
            })?;
        }
        self.package.formats = formats;
        Ok(())
    }

    /// `xsl:strip-space` and `xsl:preserve-space` (§4.4.2)
    fn spaces(&mut self, declarations: &[Declaration]) -> Result<()> {
        for d in declarations {
            let strip = d.elem.is("strip-space");
            if !strip && !d.elem.is("preserve-space") {
                continue;
            }
            for token in d.elem.required("elements")?.split_ascii_whitespace() {
                let test = name_test(&d.elem, token, d.elem.scope.xpath_namespace.as_deref())?;
                let conflict = self
                    .package
                    .spaces
                    .iter()
                    .any(|r| r.test == test && r.precedence == d.precedence && r.strip != strip);
                if conflict {
                    return Err(d.elem.error("XTSE0270", format!("whitespace in '{token}' is stripped and preserved")));
                }
                self.package.spaces.push(SpaceRule { test, strip, precedence: d.precedence });
            }
        }
        // The best rule first.
        self.package.spaces.sort_by_key(|r| (std::cmp::Reverse(r.precedence), std::cmp::Reverse(r.test.priority())));
        Ok(())
    }

    /// `xsl:character-map` (§26.1)
    fn character_maps(&mut self, declarations: &[Declaration]) -> Result<()> {
        type Map = (Vec<QName>, Vec<(char, String)>);
        let mut maps: HashMap<QName, Winner<Map>> = HashMap::new();
        let mut places: HashMap<QName, &Elem> = HashMap::new();
        for d in declarations.iter().filter(|d| d.elem.is("character-map")) {
            let elem = &d.elem;
            let name = self.declared_name(elem, elem.required("name")?)?;
            let used = elem.qnames(elem.attr("use-character-maps").unwrap_or_default())?;
            let mut characters = Vec::new();
            for child in elem.elements() {
                check(child)?;
                let character = child.required("character")?;
                let mut chars = character.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else {
                    return Err(child.error("XTSE0020", format!("'{character}' is not a single character")));
                };
                characters.push((c, child.required("string")?.to_owned()));
            }
            places.insert(name.clone(), elem);
            declare(&mut maps, name.clone(), d.precedence, (used, characters), || {
                elem.error("XTSE1580", format!("the character map '{}' is declared twice", name.lexical()))
            });
        }
        let maps: HashMap<QName, Map> = winners(maps)?.into_iter().collect();
        let mut sorted: Vec<_> = maps.iter().collect();
        sorted.sort_by_cached_key(|(name, _)| name.eqname());
        for (name, (used, _)) in sorted {
            let error = |code: &str, message: String| match places.get(name) {
                Some(elem) => elem.error(code, message),
                None => error(code, message),
            };
            if let Some(missing) = used.iter().find(|n| !maps.contains_key(n)) {
                return Err(error("XTSE1590", format!("there is no character map '{}'", missing.lexical())));
            }
            // Looks for cycles.
            let mut seen = HashSet::new();
            let mut open: Vec<&QName> = used.iter().collect();
            while let Some(next) = open.pop() {
                if next == name {
                    let message = format!("the character map '{}' uses itself", name.lexical());
                    return Err(error("XTSE1600", message));
                }
                if seen.insert(next) {
                    open.extend(maps.get(next).into_iter().flat_map(|(used, _)| used));
                }
            }
        }
        self.package.character_maps = maps;
        Ok(())
    }

    /// The index of a mode. Modes that are only used exist as well, unless
    /// they must be declared.
    pub(super) fn mode(&mut self, elem: &Elem, name: Option<QName>) -> Result<usize> {
        if let Some(mode) = self.package.modes.get(&name) {
            return Ok(*mode);
        }
        if self.declared_modes {
            let name = name.map_or("#unnamed".to_owned(), |n| n.lexical());
            return Err(elem.error("XTSE3085", format!("the mode '{name}' is not declared")));
        }
        Ok(self.new_mode(name))
    }

    pub(super) fn new_mode(&mut self, name: Option<QName>) -> usize {
        let index = self.shared.program.modes.len();
        self.shared.program.modes.push(Mode {
            name: name.clone(),
            rules: Vec::new(),
            no_match: NoMatch::TextOnlyCopy,
            fail_on_multiple: false,
            warn_no_match: false,
            warn_multiple: false,
            typed: Typed::Unspecified,
            visibility: if self.package.explicit { Visibility::Private } else { Visibility::Public },
            accumulators: Vec::new(),
            streamable: false,
            by_name: HashMap::new(),
            general: RuleList::default(),
            others: RuleList::default(),
            package: self.index,
            declared: false,
        });
        self.package.modes.insert(name, index);
        index
    }

    /// `xsl:mode` (§6.6.1)
    fn modes(&mut self, declarations: &[Declaration]) -> Result<()> {
        type Key = (Option<QName>, String);
        let mut properties: HashMap<Key, Winner<(String, Rc<Elem>)>> = HashMap::new();
        for d in declarations.iter().filter(|d| d.elem.is("mode")) {
            let elem = &d.elem;
            let name = elem.attr("name").map(|n| self.declared_name(elem, n)).transpose()?;
            if let Some(existing) = self.package.modes.get(&name) {
                let mode = self.shared.program.modes.get(*existing);
                if mode.is_some_and(|m| m.package != self.index) {
                    let name = name.map(|n| n.lexical()).unwrap_or_default();
                    return Err(elem.error("XTSE3050", format!("the mode '{name}' comes from a used package")));
                }
            } else {
                self.new_mode(name.clone());
            }
            if let Some(mode) = self.package.modes.get(&name).and_then(|i| self.shared.program.modes.get_mut(*i)) {
                mode.declared = true;
            }
            for (property, value) in elem.attributes.iter().filter(|(n, _)| n.namespace().is_none()) {
                let property = property.local_name();
                if property == "name" || crate::syntax::STANDARD.contains(&property) {
                    continue;
                }
                let value = match crate::syntax::boolean(value) {
                    Some(b) => b.to_string(),
                    None => value.split_ascii_whitespace().collect::<Vec<_>>().join(" "),
                };
                if name.is_none() && property == "visibility" && matches!(value.as_str(), "public" | "final") {
                    return Err(elem.error("XTSE0020", "the unnamed mode is always private"));
                }
                let value = match property {
                    "use-accumulators" => {
                        let mut names: Vec<String> = value
                            .split_ascii_whitespace()
                            .map(|n| if n == "#all" { Ok(n.to_owned()) } else { Ok(elem.qname(n)?.eqname()) })
                            .collect::<Result<_>>()?;
                        names.sort();
                        names.join(" ")
                    }
                    _ => value,
                };
                let key = (name.clone(), property.to_owned());
                if properties.get(&key).is_some_and(|w| w.precedence == d.precedence && w.value.0 == value) {
                    continue;
                }
                declare(&mut properties, key, d.precedence, (value, Rc::clone(elem)), || {
                    elem.error("XTSE0545", format!("there are several values of '{property}'"))
                });
            }
        }
        let mut streams = false;
        for ((name, property), (value, elem)) in winners(properties)? {
            let Some(mode) = self.package.modes.get(&name).and_then(|i| self.shared.program.modes.get_mut(*i)) else {
                continue;
            };
            match property.as_str() {
                "on-no-match" => {
                    mode.no_match = match value.as_str() {
                        "deep-copy" => NoMatch::DeepCopy,
                        "shallow-copy" => NoMatch::ShallowCopy,
                        "deep-skip" => NoMatch::DeepSkip,
                        "shallow-skip" => NoMatch::ShallowSkip,
                        "fail" => NoMatch::Fail,
                        _ => NoMatch::TextOnlyCopy,
                    };
                }
                "streamable" => {
                    mode.streamable = value == "true";
                    streams |= mode.streamable;
                }
                "on-multiple-match" => mode.fail_on_multiple = value == "fail",
                "warning-on-no-match" => mode.warn_no_match = value == "true",
                "warning-on-multiple-match" => mode.warn_multiple = value == "true",
                "typed" => {
                    mode.typed = match value.as_str() {
                        "true" => Typed::Required,
                        "false" => Typed::Forbidden,
                        "strict" => Typed::Strict,
                        "lax" => Typed::Lax,
                        _ => Typed::Unspecified,
                    };
                }
                "visibility" => {
                    mode.visibility = Visibility::parse(&value)
                        .ok_or_else(|| elem.error("XTSE0020", format!("'{value}' is not a visibility")))?;
                    if let Some(name) = name {
                        self.mode_visibility.insert(name, mode.visibility);
                    }
                }
                _ => {}
            }
        }
        self.shared.program.streams |= streams;
        Ok(())
    }

    /// `use-accumulators` of modes; the accumulators are known now.
    fn mode_accumulators(&mut self, declarations: &[Declaration]) -> Result<()> {
        for d in declarations.iter().filter(|d| d.elem.is("mode")) {
            if let Some(value) = d.elem.attr("use-accumulators") {
                let used = self.accumulator_list(&d.elem, value)?;
                let name = d.elem.attr("name").map(|n| self.declared_name(&d.elem, n)).transpose()?;
                let mode = self.package.modes.get(&name).copied();
                if let Some(mode) = mode.and_then(|i| self.shared.program.modes.get_mut(i)) {
                    mode.accumulators = used;
                }
            }
        }
        Ok(())
    }

    /// The names of templates, variables, functions and attribute sets.
    fn names(&mut self, declarations: &[Declaration], bodies: &mut Bodies) -> Result<()> {
        let mut templates: HashMap<QName, Winner<usize>> = HashMap::new();
        let mut variables: HashMap<QName, Winner<Rc<Elem>>> = HashMap::new();
        let mut functions: HashMap<(QName, usize), Winner<Rc<Elem>>> = HashMap::new();
        let mut sets: BTreeMap<String, (QName, Vec<Rc<Elem>>)> = BTreeMap::new();
        for d in declarations {
            let elem = &d.elem;
            match elem.xsl() {
                Some("template") => {
                    self.template_syntax(elem)?;
                    let place = bodies.templates.len();
                    bodies.templates.push((d.clone(), None));
                    if let Some(name) = elem.attr("name") {
                        let name = self.declared_name(elem, name)?;
                        declare(&mut templates, name.clone(), d.precedence, place, || {
                            elem.error("XTSE0660", format!("there are two templates '{}'", name.lexical()))
                        });
                    }
                }
                Some("variable" | "param") => {
                    let name = self.declared_name(elem, elem.required("name")?)?;
                    declare(&mut variables, name.clone(), d.precedence, Rc::clone(elem), || {
                        elem.error("XTSE0630", format!("${} is declared twice", name.lexical()))
                    });
                }
                Some("function") => {
                    let name = self.function_name(elem)?;
                    let arity = elem.elements().take_while(|c| c.is("param")).count();
                    let flags = (elem.flag("override-extension-function"), elem.flag("override"));
                    if matches!(flags, (Some(a), Some(b)) if a != b) {
                        let message = "'override' and 'override-extension-function' contradict each other";
                        return Err(elem.error("XTSE0020", message));
                    }
                    let is_constructor = arity == 1
                        && self
                            .package
                            .schema
                            .as_ref()
                            .and_then(|s| s.components().type_definition(&name))
                            .is_some_and(|t| t.is_simple());
                    if is_constructor {
                        let message = format!("{}#1 is the constructor function of an imported type", name.lexical());
                        return Err(elem.error("XTSE0770", message));
                    }
                    if flags.0.or(flags.1) == Some(false)
                        && (self.shared.program.extensions.lookup(&name, arity).is_some()
                            || crate::functions::library(self.index, self.shared.streaming)?
                                .lookup(&name, arity)
                                .is_some())
                    {
                        continue;
                    }
                    declare(&mut functions, (name.clone(), arity), d.precedence, Rc::clone(elem), || {
                        elem.error("XTSE0770", format!("there are two functions {}#{arity}", name.lexical()))
                    });
                }
                Some("attribute-set") => {
                    let name = self.declared_name(elem, elem.required("name")?)?;
                    sets.entry(name.eqname()).or_insert_with(|| (name, Vec::new())).1.push(Rc::clone(elem));
                }
                _ => {}
            }
        }
        for (name, place) in winners(templates)? {
            let symbol = self.new_symbol(super::packages::TEMPLATE);
            let Some((d, slot)) = bodies.templates.get_mut(place) else { continue };
            *slot = Some(symbol);
            let visibility = visibility(&d.elem)?;
            self.add_name(&d.elem.clone(), super::packages::TEMPLATE, &name, 0, symbol, visibility)?;
        }
        for (name, elem) in winners(variables)? {
            let symbol = self.new_symbol(super::packages::VARIABLE);
            let visibility = if elem.is("param") { Some(Visibility::Public) } else { visibility(&elem)? };
            if elem.is("param") {
                self.params.insert(symbol);
            }
            self.add_name(&elem, super::packages::VARIABLE, &name, 0, symbol, visibility)?;
            bodies.variables.push((elem, symbol));
        }
        for ((name, arity), elem) in winners(functions)? {
            let symbol = self.new_symbol(super::packages::FUNCTION);
            self.add_name(&elem, super::packages::FUNCTION, &name, arity, symbol, visibility(&elem)?)?;
            bodies.functions.push((elem, symbol));
        }
        for (name, elems) in sets.into_values() {
            let symbol = self.new_symbol(super::packages::ATTRIBUTE_SET);
            let mut result: Option<Visibility> = None;
            for elem in &elems {
                let own = visibility(elem)?;
                if result.is_some() && own.is_some() && result != own {
                    return Err(elem.error("XTSE0010", "the declarations of the set differ in their visibility"));
                }
                result = result.or(own);
            }
            if let Some(elem) = elems.first() {
                self.add_name(elem, super::packages::ATTRIBUTE_SET, &name, 0, symbol, result)?;
            }
            bodies.sets.push((elems, symbol));
        }
        Ok(())
    }

    pub(super) fn function_name(&self, elem: &Elem) -> Result<QName> {
        let name = self.declared_name(elem, elem.required("name")?)?;
        if name.namespace().is_none() {
            return Err(elem.error("XTSE0740", "the name of a function must be in a namespace"));
        }
        Ok(name)
    }

    pub(super) fn template_syntax(&self, elem: &Elem) -> Result<()> {
        let matching = elem.attr("match").is_some();
        if !matching && elem.attr("name").is_none() {
            return Err(elem.error("XTSE0500", "there is neither a name nor a pattern"));
        }
        if !matching && (elem.attr("mode").is_some() || elem.attr("priority").is_some()) {
            return Err(elem.error("XTSE0500", "'mode' and 'priority' are only permitted with 'match'"));
        }
        if elem.attr("name").is_none() && elem.attr("visibility").is_some() {
            return Err(elem.error("XTSE0500", "'visibility' is only permitted with 'name'"));
        }
        Ok(())
    }

    /// Implementations of functions without their bodies, so that
    /// expressions know their types.
    fn function_signatures(&mut self, bodies: &Bodies) -> Result<()> {
        for (elem, symbol) in &bodies.functions {
            self.declare_function(elem, *symbol)?;
        }
        Ok(())
    }

    pub(super) fn declare_function(&mut self, elem: &Elem, symbol: usize) -> Result<()> {
        let mut params = Vec::new();
        for param in elem.elements().take_while(|c| c.is("param")) {
            params.push(self.sequence_type(param)?.unwrap_or_else(SequenceType::any));
        }
        if params.is_empty()
            && elem.attr("streamability").is_some_and(|s| s.trim_matches(is_xml_whitespace) != "unclassified")
        {
            return Err(elem.error("XTSE3155", "a function without parameters has no streamability"));
        }
        let ty = self.sequence_type(elem)?;
        let new_each_time = elem.attr("new-each-time").map(str::trim).and_then(crate::syntax::boolean);
        // `cache` is only a hint, and does not allow what the other attribute forbids.
        let cache = new_each_time.map_or(elem.flag("cache") == Some(true), |is_new| !is_new);
        let function = Function {
            params,
            ty,
            body: Vec::new(),
            slots: 0,
            cache,
            new_each_time,
            streamability: Streamability::parse(elem.attr("streamability")),
        };
        let index = self.shared.program.functions.len();
        let name = elem.attr("name").unwrap_or_default();
        self.shared.program.places.add(
            (ProfileKind::Function, index),
            name,
            elem.module().as_deref(),
            elem.node.line(),
        );
        self.shared.program.functions.push(function);
        self.bind(super::packages::FUNCTION, symbol, index);
        Ok(())
    }

    fn bodies(&mut self, bodies: &Bodies) -> Result<()> {
        for (elem, symbol) in &bodies.variables {
            match self.global(elem) {
                Ok(index) => self.bind(super::packages::VARIABLE, *symbol, index),
                Err(e) => self.tolerate(e)?,
            }
        }
        for (elem, symbol) in &bodies.functions {
            self.function_body(elem, *symbol).or_else(|e| self.tolerate(e))?;
        }
        for (elems, symbol) in &bodies.sets {
            match self.attribute_set(elems) {
                Ok(index) => self.bind(super::packages::ATTRIBUTE_SET, *symbol, index),
                Err(e) => self.tolerate(e)?,
            }
        }
        for (d, symbol) in &bodies.templates {
            self.template_with_rules(d, *symbol).or_else(|e| self.tolerate(e))?;
        }
        Ok(())
    }

    fn template_with_rules(&mut self, d: &Declaration, symbol: Option<usize>) -> Result<()> {
        let index = self.template(&d.elem)?;
        if let Some(symbol) = symbol {
            self.bind(super::packages::TEMPLATE, symbol, index);
        }
        if d.elem.attr("match").is_some() {
            self.rules(d.elem.as_ref(), index, (d.precedence, d.lowest, d.order), None)?;
        }
        Ok(())
    }

    /// Whether the component is abstract: then its body must be empty.
    pub(super) fn is_abstract(&self, elem: &Elem) -> Result<bool> {
        if visibility(elem)? != Some(Visibility::Abstract) {
            return Ok(false);
        }
        let body = elem.children.iter().any(|c| match c {
            Child::Elem(e) => !e.is("param") && !e.is("context-item"),
            Child::Text(_) => true,
        });
        if body || elem.attr("select").is_some() || elem.attr("match").is_some() {
            return Err(elem.error("XTSE0010", "an abstract component has no content"));
        }
        Ok(true)
    }

    /// Compiles a global variable or parameter (§9.5).
    pub(super) fn global(&mut self, elem: &Elem) -> Result<usize> {
        let name = self.declared_name(elem, elem.required("name")?)?;
        // A global variable is not in scope in its own declaration.
        let mut unit = Unit { itself: Some(name.clone()), ..Unit::default() };
        let is_param = elem.is("param");
        let required = elem.flag("required") == Some(true);
        if elem.flag("tunnel") == Some(true) {
            return Err(elem.error("XTSE0020", "a global parameter is never a tunnel parameter"));
        }
        let is_abstract = self.is_abstract(elem)?;
        let mut value = self.value(elem, &mut unit, if is_param { "XTTE0590" } else { "XTTE0570" })?;
        if required && (elem.attr("select").is_some() || !elem.children.is_empty()) {
            return Err(elem.error("XTSE0010", "a required parameter has no default value"));
        }
        if is_abstract {
            value.content = Content::Body(vec![Instr::Failure(not_implemented(elem))]);
        }
        let fixed = if elem.flag("static") == Some(true) { self.statics.get(&name).cloned() } else { None };
        // Without a default value that has the type, there must be one.
        let implicit = is_param
            && elem.attr("select").is_none()
            && elem.children.is_empty()
            && value
                .ty
                .as_ref()
                .is_some_and(|t| t.item.is_some() && matches!(t.occurrence, Occurrence::One | Occurrence::OneOrMore));
        let index = self.shared.program.globals.len();
        let text = format!("${}", name.lexical());
        self.shared.program.places.add(
            (ProfileKind::Variable, index),
            text.as_str(),
            elem.module().as_deref(),
            elem.node.line(),
        );
        self.shared.program.globals.push(Global {
            name,
            value,
            slots: unit.slots,
            is_param,
            required: required || implicit,
            is_open: false,
            fixed,
            package: self.index,
        });
        Ok(index)
    }

    /// Compiles the body of a declared function (§10.3).
    pub(super) fn function_body(&mut self, elem: &Elem, symbol: usize) -> Result<()> {
        let streamable =
            elem.attr("streamability").is_some_and(|s| s.trim_matches(is_xml_whitespace) != "unclassified");
        let mut unit = Unit { overriding: self.in_override, streamable, ..Unit::default() };
        let mut params = 0;
        for param in elem.elements().take_while(|c| c.is("param")) {
            check(param)?;
            let name = self.declared_name(param, param.required("name")?)?;
            if unit.find(&name).is_some() {
                return Err(param.error("XTSE0580", format!("there are two parameters ${}", name.lexical())));
            }
            if param.attr("select").is_some() || !param.children.is_empty() || param.attr("static").is_some() {
                return Err(param.error("XTSE0760", "a parameter of a function has no default value"));
            }
            if param.flag("required") == Some(false) || param.flag("tunnel") == Some(true) {
                return Err(
                    param.error("XTSE0020", "parameters of functions are required and are no tunnel parameters")
                );
            }
            unit.declare(name);
            params += 1;
        }
        let body = if self.is_abstract(elem)? {
            vec![Instr::Failure(not_implemented(elem))]
        } else {
            self.constructor(elem, &mut unit, params)?
        };
        let index = self.shared.program.function_symbols.get(symbol).copied().unwrap_or_default();
        if let Some(function) = self.shared.program.functions.get_mut(index) {
            function.body = body;
            function.slots = unit.slots;
        }
        Ok(())
    }

    /// Compiles the declarations of an attribute set (§10.2).
    pub(super) fn attribute_set(&mut self, elems: &[Rc<Elem>]) -> Result<usize> {
        let mut unit = Unit { overriding: self.in_override, ..Unit::default() };
        let mut parts = Vec::new();
        let mut name = QName::local("");
        let streamable = elems.iter().any(|e| e.flag("streamable") == Some(true));
        for elem in elems {
            name = self.declared_name(elem, elem.required("name")?)?;
            let used = self.sets(elem, elem.attr("use-attribute-sets"))?;
            let body = if self.is_abstract(elem)? {
                vec![Instr::Failure(not_implemented(elem))]
            } else {
                self.constructor(elem, &mut unit, 0)?
            };
            parts.push((used, body));
        }
        let index = self.shared.program.sets.len();
        self.shared.program.sets.push(AttributeSet { name, parts, slots: unit.slots, package: self.index, streamable });
        Ok(index)
    }

    /// The symbols of attribute sets.
    pub(super) fn sets(&mut self, elem: &Elem, value: Option<&str>) -> Result<Vec<usize>> {
        elem.qnames(value.unwrap_or_default())
            .map_err(|e| if e.is("XTSE0020") { elem.error("XTSE0710", e.message()) } else { e })?
            .into_iter()
            .map(|name| {
                if name.is(Some(XSL), "original") {
                    if let Some(symbol) = self.original_symbol(elem, super::packages::ATTRIBUTE_SET)? {
                        return Ok(symbol);
                    }
                }
                match self.package.sets.get(&name) {
                    Some((symbol, visibility)) if *visibility != Visibility::Hidden => Ok(*symbol),
                    _ => Err(elem.error("XTSE0710", format!("there is no attribute set '{}'", name.lexical()))),
                }
            })
            .collect()
    }

    /// Whether the rule is for a mode that is declared to be streamable.
    pub(super) fn is_streamable_rule(&self, elem: &Elem) -> bool {
        if elem.attr("match").is_none() {
            return false;
        }
        let is_streamable = |name: Option<QName>| {
            let mode = self.package.modes.get(&name).and_then(|i| self.shared.program.modes.get(*i));
            mode.is_some_and(|m| m.streamable)
        };
        let default = elem.scope.default_mode.clone();
        elem.attr("mode").unwrap_or("#default").split_ascii_whitespace().any(|token| match token {
            "#unnamed" => is_streamable(None),
            "#default" => is_streamable(default.clone()),
            "#all" => {
                self.package.modes.values().any(|i| self.shared.program.modes.get(*i).is_some_and(|m| m.streamable))
            }
            _ => elem.scope.qname(token, "XTSE0550").is_ok_and(|name| is_streamable(Some(name))),
        })
    }

    /// Compiles a template (§6.1, §10.1).
    pub(super) fn template(&mut self, elem: &Elem) -> Result<usize> {
        let streamable = self.is_streamable_rule(elem);
        let mut unit = Unit { overriding: self.in_override, streamable, ..Unit::default() };
        let mut context = ContextItem::default();
        let mut skip = 0;
        let mut params = Vec::new();
        for child in elem.elements() {
            if child.is("context-item") {
                check(child)?;
                if skip > 0 {
                    return Err(child.error("XTSE0010", "must be the first element"));
                }
                context = self.context_item_of(child)?;
                if elem.attr("name").is_none() && context.usage != Usage::Required && child.attr("use").is_some() {
                    return Err(child.error("XTSE0020", "a template rule always has a context item"));
                }
            } else if child.is("param") {
                let param = self.param(child, &mut unit, true)?;
                if params.iter().any(|p: &Param| p.name == param.name) {
                    let message = format!("there are two parameters ${}", param.name.lexical());
                    return Err(child.error("XTSE0580", message));
                }
                params.push(param);
            } else {
                break;
            }
            skip += 1;
        }
        let is_abstract = self.is_abstract(elem)?;
        let body = if is_abstract { Vec::new() } else { self.constructor(elem, &mut unit, skip)? };
        let ty = self.sequence_type(elem)?;
        let index = self.shared.program.templates.len();
        let text = elem.attr("match").or(elem.attr("name")).unwrap_or_default();
        self.shared.program.places.add(
            (ProfileKind::Template, index),
            text,
            elem.module().as_deref(),
            elem.node.line(),
        );
        self.shared.program.templates.push(Template { is_abstract, params, ty, body, slots: unit.slots, context });
        Ok(index)
    }

    /// A mode that rules outside of `xsl:override` can be added to (§3.5.4).
    fn own_mode(&mut self, elem: &Elem, name: Option<QName>) -> Result<usize> {
        let mode = self.mode(elem, name)?;
        if self.shared.program.modes.get(mode).is_some_and(|m| m.package != self.index) {
            return Err(elem.error("XTSE3050", "rules for a mode of a used package must be in xsl:override"));
        }
        Ok(mode)
    }

    /// Adds the rules of a template to its modes. Templates in
    /// `xsl:override` belong to a mode of a used package.
    pub(super) fn rules(
        &mut self,
        elem: &Elem,
        template: usize,
        (precedence, lowest, order): (usize, usize, usize),
        override_modes: Option<&[usize]>,
    ) -> Result<()> {
        let unit = Unit::default();
        let pattern = self.pattern(elem, &unit, elem.required("match")?)?;
        let explicit = match elem.attr("priority") {
            Some(value) => {
                let value = nimloth_xdm::atomic::cast_from_str(value, nimloth_xdm::AtomicType::Decimal);
                value.ok().and_then(|v| v.to_f64())
            }
            None => None,
        };
        let alternatives = match explicit {
            Some(priority) => vec![(pattern, priority)],
            None => alternatives(pattern),
        };
        let mut modes = Vec::new();
        let mut all = false;
        match (override_modes, elem.attr("mode")) {
            (Some(given), _) => modes.extend_from_slice(given),
            (None, None) => modes.push(self.own_mode(elem, elem.scope.default_mode.clone())?),
            (None, Some(value)) => {
                let mut names = HashSet::new();
                for token in value.split_ascii_whitespace() {
                    let name = match token {
                        "#all" => {
                            all = true;
                            continue;
                        }
                        "#default" => elem.scope.default_mode.clone(),
                        "#unnamed" => None,
                        "#current" => return Err(elem.error("XTSE0550", "'#current' is not permitted here")),
                        _ => Some(elem.mode_name(token, "XTSE0550").map_err(|e| {
                            if e.is("XTSE0550") && token.starts_with('#') {
                                elem.error("XTSE0550", e.message())
                            } else {
                                e
                            }
                        })?),
                    };
                    if !names.insert(name.clone()) {
                        return Err(elem.error("XTSE0550", "a mode is named twice"));
                    }
                    modes.push(self.own_mode(elem, name)?);
                }
                if (names.is_empty() && !all) || (all && !names.is_empty()) {
                    return Err(elem.error("XTSE0550", format!("'{value}' is not a list of modes")));
                }
            }
        }
        // Parts of a union are like rules that follow each other.
        let text: Arc<str> = Arc::from(elem.attr("match").unwrap_or_default());
        for (pattern, priority) in alternatives {
            let pattern = share(pattern);
            let key = (ProfileKind::Pattern, Arc::as_ptr(&pattern) as usize);
            self.shared.program.places.add(key, Arc::clone(&text), elem.module().as_deref(), elem.node.line());
            let rule = Rule { pattern, template, precedence, lowest, priority, order };
            if all {
                self.all_modes.push(rule);
                continue;
            }
            for mode in &modes {
                let Some(mode) = self.shared.program.modes.get_mut(*mode) else { continue };
                let mut rule = rule.clone();
                if mode.package != self.index && matches!(mode.typed, Typed::Strict | Typed::Lax) {
                    // Rules of the package of the mode are changed at its end.
                    let strict = mode.typed == Typed::Strict;
                    let pattern = typed(&rule.pattern, self.package.schema.as_ref(), strict)
                        .map_err(|e| locate_at(e, &elem.node, None))?;
                    rule.pattern = self.shared.program.places.moved(&rule.pattern, share(pattern));
                }
                mode.rules.push(rule);
            }
        }
        Ok(())
    }

    /// Compiles `xsl:context-item` and `xsl:global-context-item`.
    fn context_item_of(&self, elem: &Elem) -> Result<ContextItem> {
        let ty = self.sequence_type(elem)?;
        if ty.as_ref().is_some_and(|t| t.item.is_none() || t.occurrence != Occurrence::One) {
            return Err(elem.error("XTSE0020", "the type must be an item type"));
        }
        let usage = match elem.attr("use").map(str::trim) {
            Some("required") => Usage::Required,
            Some("absent") => Usage::Absent,
            _ => Usage::Optional,
        };
        if usage == Usage::Absent && ty.is_some() {
            let code = if elem.is("context-item") { "XTSE3088" } else { "XTSE3089" };
            return Err(elem.error(code, "there is a type although there is no context item"));
        }
        Ok(ContextItem { ty, usage })
    }

    fn context_item(&mut self, declarations: &[Declaration]) -> Result<()> {
        let mut modules = Vec::new();
        for d in declarations.iter().filter(|d| d.elem.is("global-context-item")) {
            let context = self.context_item_of(&d.elem)?;
            let module = d.elem.node.parent();
            if modules.contains(&module) {
                return Err(d.elem.error("XTSE3087", "there are several declarations in the module"));
            }
            if !modules.is_empty() && !context.is_same(&self.package.context) {
                return Err(d.elem.error("XTSE3087", "there are several declarations that differ"));
            }
            self.package.context = context;
            modules.push(module);
        }
        Ok(())
    }

    /// Registers the names of keys (§20.2.1).
    fn key_names(&mut self, declarations: &[Declaration]) -> Result<()> {
        let mut properties: HashMap<QName, (bool, Option<String>)> = HashMap::new();
        for d in declarations.iter().filter(|d| d.elem.is("key")) {
            let elem = &d.elem;
            let name = self.declared_name(elem, elem.required("name")?)?;
            let composite = elem.flag("composite") == Some(true);
            let collation = match elem.attr("collation") {
                Some(uri) => Some(self.collation(elem, uri)?),
                None => elem.scope.collation.clone(),
            };
            let collation = collation.filter(|c| c != namespaces::CODEPOINT_COLLATION);
            match properties.get(&name) {
                Some((c, _)) if *c != composite => {
                    return Err(elem.error("XTSE1222", "declarations of the key differ in 'composite'"));
                }
                Some((_, c)) if *c != collation => {
                    return Err(elem.error("XTSE1220", "declarations of the key differ in their collation"));
                }
                Some(_) => {}
                None => {
                    properties.insert(name.clone(), (composite, collation.clone()));
                    let index = self.shared.program.keys.len();
                    self.shared.program.keys.push(Key { definitions: Vec::new(), composite, collation });
                    self.package.keys.insert(name, index);
                }
            }
        }
        Ok(())
    }

    /// The URI of a collation that must be known.
    pub(super) fn collation(&self, elem: &Elem, uri: &str) -> Result<String> {
        let uri = uri.trim_matches(is_xml_whitespace);
        let absolute = match &elem.scope.base {
            Some(base) if !uri::is_absolute(uri) => uri::resolve(base, uri).unwrap_or_else(|| uri.to_owned()),
            _ => uri.to_owned(),
        };
        nimloth_functions::Collation::from_uri(&absolute)
            .map_err(|_| elem.error("XTSE1210", format!("there is no collation '{uri}'")))?;
        Ok(absolute)
    }

    fn keys(&mut self, declarations: &[Declaration]) -> Result<()> {
        for d in declarations.iter().filter(|d| d.elem.is("key")) {
            let elem = &d.elem;
            let name = self.declared_name(elem, elem.required("name")?)?;
            let mut unit = Unit::default();
            let pattern = self.located_pattern(elem, &unit, elem.required("match")?)?;
            let content = match elem.attr("use") {
                Some(_) if !elem.children.is_empty() => {
                    return Err(elem.error("XTSE1205", "there is both content and the attribute 'use'"));
                }
                Some(source) => Content::Select(self.expression(elem, &unit, source)?),
                None if elem.children.is_empty() => {
                    return Err(elem.error("XTSE1205", "there is neither content nor the attribute 'use'"));
                }
                None => Content::Body(self.constructor(elem, &mut unit, 0)?),
            };
            let definition =
                KeyDefinition { pattern, content, slots: unit.slots, compatible: elem.scope.is_backwards() };
            let key = self.package.keys.get(&name).copied();
            if let Some(key) = key.and_then(|i| self.shared.program.keys.get_mut(i)) {
                key.definitions.push(definition);
            }
        }
        Ok(())
    }

    /// Registers the names of accumulators (§18.2).
    fn accumulator_names(&mut self, declarations: &[Declaration]) -> Result<()> {
        let mut names: HashMap<QName, Winner<()>> = HashMap::new();
        for d in declarations.iter().filter(|d| d.elem.is("accumulator")) {
            let name = self.declared_name(&d.elem, d.elem.required("name")?)?;
            declare(&mut names, name.clone(), d.precedence, (), || {
                d.elem.error("XTSE3350", format!("there are two accumulators '{}'", name.lexical()))
            });
        }
        for (name, ()) in winners(names)? {
            let index = self.shared.program.accumulators.len();
            self.shared.program.accumulators.push(Accumulator {
                initial: Xp::Failure(error("XTDE3400", "the accumulator is not initialized")),
                ty: None,
                rules: Vec::new(),
            });
            self.package.accumulators.insert(name, index);
        }
        Ok(())
    }

    /// The accumulators in a `use-accumulators` attribute.
    pub(super) fn accumulator_list(&self, elem: &Elem, value: &str) -> Result<Vec<usize>> {
        let mut out = Vec::new();
        let mut names = HashSet::new();
        let tokens: Vec<&str> = value.split_ascii_whitespace().collect();
        for token in &tokens {
            if *token == "#all" {
                if tokens.len() > 1 {
                    return Err(elem.error("XTSE3300", "'#all' must be the only value"));
                }
                out.extend(self.package.accumulators.values().copied());
                continue;
            }
            let name = elem.name_or(token, "XTSE3300")?;
            if !names.insert(name.clone()) {
                return Err(elem.error("XTSE3300", "an accumulator is named twice"));
            }
            match self.package.accumulators.get(&name) {
                Some(index) => out.push(*index),
                None => return Err(elem.error("XTSE3300", format!("there is no accumulator '{}'", name.lexical()))),
            }
        }
        Ok(out)
    }

    fn accumulators(&mut self, declarations: &[Declaration]) -> Result<()> {
        for d in declarations.iter().filter(|d| d.elem.is("accumulator")) {
            let elem = &d.elem;
            let name = self.declared_name(elem, elem.required("name")?)?;
            let initial = self.required(elem, &Unit::default(), "initial-value")?;
            let ty = self.sequence_type(elem)?;
            let mut rules = Vec::new();
            for rule in elem.elements() {
                check(rule)?;
                let mut unit = Unit::default();
                let pattern = self.located_pattern(rule, &unit, rule.required("match")?)?;
                let slot = unit.declare(QName::local("value"));
                let content = match rule.attr("select") {
                    Some(_) if !rule.children.is_empty() => {
                        return Err(rule.error("XTSE0010", "there is both content and the attribute 'select'"));
                    }
                    Some(source) => Content::Select(self.expression(rule, &unit, source)?),
                    None => Content::Body(self.constructor(rule, &mut unit, 0)?),
                };
                let end = rule.attr("phase").map(str::trim) == Some("end");
                rules.push(AccumulatorRule { pattern, end, content, slot, slots: unit.slots });
            }
            if rules.is_empty() {
                return Err(elem.error("XTSE0010", "there is no xsl:accumulator-rule"));
            }
            rules.reverse();
            let index = self.package.accumulators.get(&name).copied();
            if let Some(a) = index.and_then(|i| self.shared.program.accumulators.get_mut(i)) {
                a.initial = initial;
                a.ty = ty;
                a.rules = rules;
            }
        }
        Ok(())
    }

    /// `xsl:output` (§26)
    fn outputs(&mut self, declarations: &[Declaration]) -> Result<()> {
        type Key = (Option<QName>, String);
        let mut properties: HashMap<Key, Winner<String>> = HashMap::new();
        let mut unions: BTreeMap<(String, String), (Option<QName>, Vec<String>)> = BTreeMap::new();
        for d in declarations.iter().filter(|d| d.elem.is("output")) {
            let elem = &d.elem;
            let name = elem.attr("name").map(|n| self.declared_name(elem, n)).transpose()?;
            self.package.outputs.entry(name.clone()).or_insert_with(|| OutputDefinition {
                parameters: BTreeMap::new(),
                character_maps: Vec::new(),
                base: elem.scope.base.as_deref().map(Arc::from),
            });
            for (property, value) in elem.attributes.iter().filter(|(n, _)| n.namespace().is_none()) {
                let property = property.local_name();
                if property == "name" || crate::syntax::STANDARD.contains(&property) && property != "version" {
                    continue;
                }
                // The attribute of the output method has another meaning on
                // this element than the standard one.
                let value = match property {
                    "cdata-section-elements" | "suppress-indentation" | "use-character-maps" => {
                        let default = property != "use-character-maps";
                        let names = element_names(&elem.scope, value, default)
                            .map_err(|e| elem.error(e.code().local_name(), e.message()))?;
                        if !default {
                            for name in elem.qnames(value)? {
                                if !self.package.character_maps.contains_key(&name) {
                                    let message = format!("there is no character map '{}'", name.lexical());
                                    return Err(elem.error("XTSE1590", message));
                                }
                            }
                        }
                        let key = (name.as_ref().map(QName::eqname).unwrap_or_default(), property.to_owned());
                        unions.entry(key).or_insert_with(|| (name.clone(), Vec::new())).1.extend(names);
                        continue;
                    }
                    "method" | "json-node-output-method" => {
                        method_name(&elem.scope, value).map_err(|e| elem.error("XTSE1570", e.message()))?
                    }
                    "parameter-document" => match &elem.scope.base {
                        Some(base) => {
                            uri::resolve(base, value.trim_matches(is_xml_whitespace)).unwrap_or_else(|| value.clone())
                        }
                        None => value.clone(),
                    },
                    // The same value can be written in several ways.
                    "allow-duplicate-names"
                    | "build-tree"
                    | "byte-order-mark"
                    | "escape-uri-attributes"
                    | "include-content-type"
                    | "indent"
                    | "omit-xml-declaration"
                    | "standalone"
                    | "undeclare-prefixes" => match crate::syntax::boolean(value) {
                        Some(yes) => if yes { "yes" } else { "no" }.to_owned(),
                        None => value.clone(),
                    },
                    _ => value.clone(),
                };
                let key = (name.clone(), property.to_owned());
                if properties.get(&key).is_some_and(|w| w.precedence == d.precedence && w.value == value) {
                    continue;
                }
                declare(&mut properties, key, d.precedence, value, || {
                    elem.error("XTSE1560", format!("there are several values of '{property}'"))
                });
            }
        }
        for ((name, property), value) in winners(properties)? {
            if let Some(output) = self.package.outputs.get_mut(&name) {
                output.parameters.insert(property, value);
            }
        }
        for ((_, property), (name, values)) in unions {
            let Some(output) = self.package.outputs.get_mut(&name) else { continue };
            if property == "use-character-maps" {
                for value in values {
                    output.character_maps.push(crate::tree::expand(&value, "XTSE0020", &|_| None)?);
                }
            } else {
                output.parameters.insert(property, values.join(" "));
            }
        }
        Ok(())
    }

    /// What can only be checked when everything is compiled.
    fn finish(&mut self) -> Result<()> {
        for call in std::mem::take(&mut self.calls) {
            let index = self.shared.program.template_symbols.get(call.symbol).copied().unwrap_or_default();
            let Some(template) = self.shared.program.templates.get(index) else { continue };
            for name in &call.params {
                let known = template.params.iter().any(|p| p.name == *name && !p.tunnel);
                if !known && !call.compatible {
                    return Err(error(
                        "XTSE0680",
                        format!("the template '{}' has no parameter ${}", call.name.lexical(), name.lexical()),
                    )
                    .with_origin(&call.origin));
                }
            }
            let is_abstract = |(symbol, visibility): &(usize, Visibility)| {
                *symbol == call.symbol && matches!(visibility, Visibility::Abstract)
            };
            if self.package.templates.values().any(is_abstract) {
                continue;
            }
            for param in template.params.iter().filter(|p| p.explicit && !p.tunnel) {
                if !call.params.contains(&param.name) {
                    return Err(error(
                        "XTSE0690",
                        format!(
                            "no value for the parameter ${} of the template '{}'",
                            param.name.lexical(),
                            call.name.lexical()
                        ),
                    )
                    .with_origin(&call.origin));
                }
            }
        }
        let mut indexes: Vec<usize> = self.package.modes.values().copied().collect();
        indexes.sort_unstable();
        let own = self.index;
        for index in indexes {
            let Some(mode) = self.shared.program.modes.get_mut(index) else { continue };
            if mode.package == own {
                mode.rules.extend(self.all_modes.iter().cloned());
                if matches!(mode.typed, Typed::Strict | Typed::Lax) {
                    let strict = mode.typed == Typed::Strict;
                    for rule in &mut mode.rules {
                        let places = &self.shared.program.places;
                        let key = (ProfileKind::Pattern, Arc::as_ptr(&rule.pattern) as usize);
                        let pattern = typed(&rule.pattern, self.package.schema.as_ref(), strict)
                            .map_err(|e| places.origin(key).map_or(e.clone(), |origin| e.with_origin(&origin)))?;
                        let pattern = share(pattern);
                        rule.pattern = self.shared.program.places.moved(&rule.pattern, pattern);
                    }
                }
            }
            sort_rules(mode);
        }
        let symbols = &self.shared.program.function_symbols;
        for (symbol, _) in self.package.functions.values() {
            if let Some(index) = symbols.get(*symbol) {
                self.package.implementations.insert(*symbol, *index);
            }
        }
        self.streamable_sets()
    }

    /// Streamable attribute sets only use streamable ones (§10.2.3). Those
    /// that use themselves are found when they are used (`XTDE0640`).
    fn streamable_sets(&self) -> Result<()> {
        let program = &self.shared.program;
        let set = |symbol: &usize| program.set_symbols.get(*symbol).and_then(|i| program.sets.get(*i));
        let mut sorted: Vec<_> = self.package.sets.iter().collect();
        sorted.sort_by_key(|(_, (symbol, _))| *symbol);
        for (name, (symbol, _)) in sorted {
            let Some(found) = set(symbol).filter(|s| s.streamable && s.package == self.index) else { continue };
            let mut used = found.parts.iter().flat_map(|(used, _)| used);
            if used.any(|u| !set(u).is_some_and(|s| s.streamable)) {
                let message = format!("the streamable attribute set '{}' uses one that is not", name.lexical());
                return Err(error("XTSE0730", message));
            }
        }
        Ok(())
    }
}

/// Puts the best rules first and indexes them by the names of elements.
pub(super) fn sort_rules(mode: &mut Mode) {
    mode.rules.sort_by(|a, b| {
        b.precedence.cmp(&a.precedence).then(b.priority.total_cmp(&a.priority)).then(b.order.cmp(&a.order))
    });
    let (mut general, mut others) = (Vec::new(), Vec::new());
    let mut by_name: HashMap<QName, Vec<usize>> = HashMap::new();
    for (i, rule) in mode.rules.iter().enumerate() {
        let reach = rule.pattern.reach();
        match reach.elements {
            Some(names) => names.into_iter().for_each(|name| by_name.entry(name).or_default().push(i)),
            None => general.push(i),
        }
        if reach.others {
            others.push(i);
        }
    }
    let list = |places| RuleList::new(places, &mode.rules);
    let by_name = by_name.into_iter().map(|(name, places)| (name, Arc::new(list(places)))).collect();
    let (general, others) = (list(general), list(others));
    (mode.by_name, mode.general, mode.others) = (by_name, general, others);
}

fn not_implemented(elem: &Elem) -> Error {
    elem.error("XTDE3052", "the component is abstract")
}

/// The explicit visibility of a component.
pub(super) fn visibility(elem: &Elem) -> Result<Option<Visibility>> {
    Ok(elem.attr("visibility").and_then(Visibility::parse))
}

/// The elements of a package that say what the default mode is.
fn with_default_mode(module: &Module) -> Vec<Rc<Elem>> {
    let mut found = Vec::new();
    let mut modules = vec![module];
    while let Some(module) = modules.pop() {
        let mut open = vec![&module.root];
        for top in module.top.iter().rev() {
            match top {
                Top::Elem(elem) => open.push(elem),
                Top::Include(module) | Top::Import(module) => modules.push(module),
            }
        }
        while let Some(elem) = open.pop() {
            let has_mode = |(name, _): &(QName, String)| {
                name.local_name() == "default-mode" && name.namespace() == elem.xsl().map_or(Some(XSL), |_| None)
            };
            if elem.attributes.iter().any(has_mode) {
                found.push(Rc::clone(elem));
            }
            open.extend(elem.elements());
        }
    }
    found
}

/// The declarations with one name.
fn named(declarations: &[Declaration], name: &str) -> Vec<Rc<Elem>> {
    declarations.iter().filter(|d| d.elem.is(name)).map(|d| Rc::clone(&d.elem)).collect()
}

/// A document with a copy of `element`.
/// Whether there is a schema for the namespace without a document (see [`nimloth_xsd::known_schema`]).
fn is_known(namespace: Option<&str>) -> bool {
    matches!(namespace, Some(namespaces::FN | namespaces::XML))
}

fn document_of(element: &nimloth_xdm::Node) -> Result<Document> {
    crate::run::tree::copy_to_document(element)
}

/// A name test such as `*`, `p:*`, `*:local` or a name.
pub(super) fn name_test(elem: &Elem, token: &str, default: Option<&str>) -> Result<NameTest> {
    if token == "*" {
        return Ok(NameTest::Any);
    }
    if let Some(local) = token.strip_prefix("*:") {
        if !nimloth_xdm::chars::is_ncname(local) {
            return Err(elem.error("XTSE0020", format!("'{token}' is not a name test")));
        }
        return Ok(NameTest::Local(Arc::from(local)));
    }
    if let Some(uri) = token.strip_prefix("Q{").and_then(|t| t.strip_suffix("}*")) {
        return Ok(NameTest::Namespace(Some(uri).filter(|u| !u.is_empty()).map(Arc::from)));
    }
    if let Some(prefix) = token.strip_suffix(":*") {
        let uri = elem
            .scope
            .namespace(prefix)
            .ok_or_else(|| elem.error("XTSE0280", format!("namespace prefix '{prefix}' is not declared")))?;
        return Ok(NameTest::Namespace(Some(Arc::from(uri))));
    }
    let name = elem.qname(token)?;
    Ok(NameTest::Name(match name.namespace() {
        None if !token.starts_with("Q{") => QName::new(default, name.local_name()),
        _ => name,
    }))
}

/// Names of elements as EQNames. Names without prefix are in the default
/// namespace of the stylesheet, if `default` is set.
pub(crate) fn element_names(scope: &Scope, value: &str, default: bool) -> Result<Vec<String>> {
    value
        .split_ascii_whitespace()
        .map(|token| {
            let name = scope.qname(token, "XTSE0020")?;
            if default && name.namespace().is_none() && !token.starts_with("Q{") {
                return Ok(QName::new(scope.namespace(""), name.local_name()).eqname());
            }
            Ok(QName::new(name.namespace(), name.local_name()).eqname())
        })
        .collect()
}

/// The name of an output method.
pub(crate) fn method_name(scope: &Scope, value: &str) -> Result<String> {
    let value = value.trim_matches(is_xml_whitespace);
    if !value.contains(':') {
        if nimloth_xml::Method::from_name(value).is_none() {
            return Err(error("XTSE1570", format!("there is no output method '{value}'")));
        }
        return Ok(value.to_owned());
    }
    Ok(scope.qname(value, "XTSE1570")?.eqname())
}
