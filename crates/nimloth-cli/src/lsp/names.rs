//! The names that documents define, and what a name at a place means.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use nimloth::editor::is_name_char;

use super::complete::form_at;
use super::json::Json;
use super::project::{Language, SCH, Source, XSD, XSL, resolved};
use super::query;
use super::scan::{Place, split, unescape};
use super::scopes::Variables;
use super::text::name_at;

pub(crate) const XML: &str = "http://www.w3.org/XML/1998/namespace";
pub(crate) const FN: &str = "http://www.w3.org/2005/xpath-functions";

/// What can have a name. The sets of names are separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Variable,
    Function,
    Template,
    Mode,
    AttributeSet,
    Key,
    Accumulator,
    Pattern,
    Rule,
    Phase,
    Diagnostic,
    Property,
    Type,
    Element,
    Attribute,
    Group,
    AttributeGroup,
    Constraint,
}

impl Kind {
    /// The numbers of the protocol for symbols and for completion.
    pub fn symbol(self) -> usize {
        match self {
            Kind::Variable => 13,
            Kind::Function | Kind::Template => 12,
            Kind::Mode | Kind::Phase => 3,
            Kind::Type => 5,
            Kind::Element | Kind::Attribute => 8,
            Kind::Key | Kind::Constraint => 20,
            Kind::Rule => 6,
            _ => 23,
        }
    }

    pub fn completion(self) -> usize {
        match self {
            Kind::Variable => 6,
            Kind::Function | Kind::Template => 3,
            Kind::Type => 7,
            _ => 18,
        }
    }
}

/// The documents of a program. The first is the one that is looked at.
pub(crate) struct Program {
    pub parts: Vec<Rc<Source>>,
    /// How many are not those of packages that it uses, whose private components it does not see.
    pub own: usize,
}

impl Program {
    /// Everything of one kind that is defined, with the index of the document.
    pub fn definitions(&self, kind: Kind) -> impl Iterator<Item = (usize, Definition)> + '_ {
        self.parts.iter().enumerate().flat_map(move |(i, source)| {
            let all = definitions(source).into_iter().filter(move |d| d.kind == kind);
            all.filter(move |d| i < self.own || d.is_public).map(move |d| (i, d))
        })
    }
}

/// Something that a document defines.
#[derive(Clone, Debug)]
pub(crate) struct Definition {
    pub kind: Kind,
    /// `{uri}local`.
    pub key: String,
    pub range: Range<usize>,
    pub name: Range<usize>,
    /// Where the name is known, if not everywhere.
    pub scope: Option<Range<usize>>,
    /// Whether it is a component that who uses the package sees.
    pub is_public: bool,
    /// What to show about it.
    pub detail: String,
}

impl Definition {
    /// Whether it is known at a place of its document.
    pub fn is_known_at(&self, offset: usize, source: &Source) -> bool {
        let end = source.text.as_str().len();
        // An element without an end tag goes on until the end.
        self.scope.as_ref().is_none_or(|s| s.contains(&offset) || offset == end && s.end == end)
    }
}

/// The namespace of a prefix in an expression.
fn prefix_uri(source: &Source, element: Option<usize>, prefix: &str) -> Option<String> {
    prefixes(source, element).into_iter().find(|(known, _)| known == prefix).map(|(_, uri)| uri)
}

/// The prefixes that expressions can use at a place.
pub(crate) fn prefixes(source: &Source, element: Option<usize>) -> Vec<(String, String)> {
    let scan = &source.scan;
    match source.language {
        Language::XQuery => {
            let mut found = query::prefixes(source.text.as_str());
            for (prefix, uri) in [("fn", FN), ("xs", XSD), ("local", "http://www.w3.org/2005/xquery-local-functions")] {
                if !found.iter().any(|(known, _)| known == prefix) {
                    found.push((prefix.to_owned(), uri.to_owned()));
                }
            }
            found
        }
        Language::Schematron => {
            let declared = (0..scan.elements.len()).filter(|i| split(scan.name(*i)).1 == "ns");
            let mut found: Vec<_> =
                declared.filter_map(|i| Some((scan.value(i, "prefix")?, scan.value(i, "uri")?))).collect();
            found.extend(scan.prefixes(element));
            found
        }
        _ => scan.prefixes(element),
    }
}

/// The key of a name as it is written at an element.
fn key(source: &Source, element: Option<usize>, name: &str, default: &str) -> String {
    key_with(|prefix| prefix_uri(source, element, prefix), name, default)
}

fn key_with(uri: impl Fn(&str) -> Option<String>, name: &str, default: &str) -> String {
    let (prefix, local) = split(name);
    let uri = match prefix {
        "" => Some(default.to_owned()),
        // It needs no declaration.
        "xml" => Some(XML.to_owned()),
        _ => uri(prefix),
    };
    format!("{{{}}}{local}", uri.unwrap_or_default())
}

/// The namespace of names without prefix in references in schemas.
fn default_namespace(source: &Source, element: usize) -> String {
    let is_schema = source.language == Language::Xsd;
    if is_schema { source.scan.namespace(Some(element), "").unwrap_or_default() } else { String::new() }
}

/// Everything that a document defines.
pub(crate) fn definitions(source: &Source) -> Vec<Definition> {
    match source.language {
        Language::Xslt => Definer::new(source).xslt(),
        Language::Schematron => Definer::new(source).schematron(),
        Language::Xsd => Definer::new(source).xsd(),
        Language::XQuery => xquery(source),
        Language::Xml | Language::Entity => Vec::new(),
    }
}

/// Whether other packages see components with this visibility.
fn is_visible(visibility: &str) -> bool {
    matches!(visibility.trim(), "public" | "final" | "abstract")
}

struct Definer<'a> {
    source: &'a Source,
    /// Whether `xsl:expose` makes components public. Which ones does not matter here.
    exposes: bool,
    found: Vec<Definition>,
}

impl<'a> Definer<'a> {
    fn new(source: &'a Source) -> Self {
        let scan = &source.scan;
        let makes_public = |i: usize| {
            scan.expanded(i) == (XSL.to_owned(), "expose")
                && scan.value(i, "visibility").is_some_and(|visibility| is_visible(&visibility))
        };
        let exposes = source.language == Language::Xslt && scan.children(scan.root()).any(makes_public);
        Self { source, exposes, found: Vec::new() }
    }

    /// Adds what the attribute `attribute` of an element names.
    fn add(&mut self, kind: Kind, element: usize, attribute: &str, scope: Option<Range<usize>>) {
        let scan = &self.source.scan;
        let Some((elem, name)) = scan.elements.get(element).zip(scan.attribute(element, attribute)) else { return };
        let text = scan.slice(&name.value).trim().to_owned();
        if text.is_empty() {
            return;
        }
        let key = match kind {
            Kind::Type | Kind::Element | Kind::Attribute | Kind::Group | Kind::AttributeGroup | Kind::Constraint => {
                format!("{{{}}}{text}", scan.value(0, "targetNamespace").unwrap_or_default())
            }
            _ => key(self.source, Some(element), &text, ""),
        };
        let detail = self.detail(kind, element, &text);
        let (range, name) = (elem.start..elem.end, name.value.clone());
        let is_public = match scan.value(element, "visibility") {
            Some(visibility) => is_visible(&visibility),
            // Parameters of a stylesheet are public if they are not static (XSLT 3.0 §9.5).
            None if kind == Kind::Variable && scope.is_none() && split(scan.name(element)).1 == "param" => {
                scan.value(element, "static").is_none_or(|is_static| !matches!(is_static.trim(), "yes" | "true" | "1"))
            }
            None => self.exposes,
        };
        self.found.push(Definition { kind, key, range, name, scope, is_public, detail });
    }

    fn detail(&self, kind: Kind, element: usize, name: &str) -> String {
        let scan = &self.source.scan;
        let typed = |element: usize| scan.value(element, "as").map(|t| format!(" as {t}")).unwrap_or_default();
        let params = || {
            let params = scan.children(Some(element)).filter(|i| split(scan.name(*i)).1 == "param");
            let params = params.map(|i| format!("${}{}", scan.value(i, "name").unwrap_or_default(), typed(i)));
            params.collect::<Vec<_>>().join(", ")
        };
        match kind {
            Kind::Variable => {
                let value = scan.value(element, "select").or_else(|| scan.value(element, "value"));
                let value = value.map(|v| format!(" := {v}")).unwrap_or_default();
                format!("${name}{}{value}", typed(element))
            }
            Kind::Function => format!("{name}({}){}", params(), typed(element)),
            Kind::Template => format!("template {name}({}){}", params(), typed(element)),
            _ => format!("{} {name}", split(scan.name(element)).1),
        }
    }

    fn xslt(mut self) -> Vec<Definition> {
        let scan = &self.source.scan;
        for index in 0..scan.elements.len() {
            let (uri, local) = scan.expanded(index);
            if uri != XSL {
                continue;
            }
            let parent = scan.elements.get(index).and_then(|e| e.parent);
            let is_global = parent.is_none_or(|p| {
                matches!(split(scan.name(p)).1, "stylesheet" | "transform" | "package" | "use-package" | "override")
            });
            match local {
                "variable" | "param" if is_global => self.add(Kind::Variable, index, "name", None),
                "variable" | "param" => {
                    let from = scan.elements.get(index).map_or(0, |e| e.end);
                    let to = parent.and_then(|p| scan.elements.get(p)).map_or(from, |p| p.end);
                    // The variables of `xsl:try` are not known in `xsl:catch`.
                    let is = |i: &usize, name| scan.expanded(*i) == (XSL.to_owned(), name);
                    let attempt = parent.filter(|p| is(p, "try"));
                    let catch = attempt.and_then(|p| scan.children(Some(p)).find(|i| *i > index && is(i, "catch")));
                    let to = catch.and_then(|i| scan.elements.get(i)).map_or(to, |e| e.start);
                    self.add(Kind::Variable, index, "name", Some(from..to));
                }
                "function" => self.add(Kind::Function, index, "name", None),
                "mode" => self.add(Kind::Mode, index, "name", None),
                "attribute-set" => self.add(Kind::AttributeSet, index, "name", None),
                "key" => self.add(Kind::Key, index, "name", None),
                "accumulator" => self.add(Kind::Accumulator, index, "name", None),
                "template" => {
                    self.add(Kind::Template, index, "name", None);
                    self.modes(index);
                }
                _ => {}
            }
        }
        self.found
    }

    /// Modes need no declaration: their template rules are what one looks for.
    fn modes(&mut self, index: usize) {
        let scan = &self.source.scan;
        let Some((elem, mode)) = scan.elements.get(index).zip(scan.attribute(index, "mode")) else { return };
        let detail = format!("template match=\"{}\"", scan.value(index, "match").unwrap_or_default());
        for text in scan.slice(&mode.value).split_ascii_whitespace().filter(|m| !m.starts_with('#')) {
            self.found.push(Definition {
                kind: Kind::Mode,
                key: key(self.source, Some(index), text, ""),
                range: elem.start..elem.end,
                name: mode.value.clone(),
                scope: None,
                is_public: false,
                detail: detail.clone(),
            });
        }
    }

    fn schematron(mut self) -> Vec<Definition> {
        let scan = &self.source.scan;
        for index in 0..scan.elements.len() {
            let (uri, local) = scan.expanded(index);
            let parent = scan.elements.get(index).and_then(|e| e.parent);
            match (uri.as_str(), local) {
                (SCH, "let") | (XSL, "variable" | "param") => {
                    let outer = parent.filter(|p| !matches!(split(scan.name(*p)).1, "schema"));
                    let scope = outer.and_then(|p| scan.elements.get(p)).map(|p| p.start..p.end);
                    self.add(Kind::Variable, index, "name", scope);
                }
                (SCH, "pattern" | "group") => self.add(Kind::Pattern, index, "id", None),
                (SCH, "rule") => self.add(Kind::Rule, index, "id", None),
                (SCH, "phase") => self.add(Kind::Phase, index, "id", None),
                (SCH, "diagnostic") => self.add(Kind::Diagnostic, index, "id", None),
                (SCH, "property") => self.add(Kind::Property, index, "id", None),
                (XSL, "function") => self.add(Kind::Function, index, "name", None),
                (XSL, "key") => self.add(Kind::Key, index, "name", None),
                _ => {}
            }
        }
        self.found
    }

    fn xsd(mut self) -> Vec<Definition> {
        let scan = &self.source.scan;
        for index in 0..scan.elements.len() {
            let parent = scan.elements.get(index).and_then(|e| e.parent);
            let is_global = parent.is_some_and(|p| {
                scan.elements.get(p).is_some_and(|e| e.parent.is_none())
                    || matches!(split(scan.name(p)).1, "redefine" | "override")
            });
            let kind = match split(scan.name(index)).1 {
                "key" | "unique" => Kind::Constraint,
                _ if !is_global => continue,
                "complexType" | "simpleType" => Kind::Type,
                "element" => Kind::Element,
                "attribute" => Kind::Attribute,
                "group" => Kind::Group,
                "attributeGroup" => Kind::AttributeGroup,
                _ => continue,
            };
            self.add(kind, index, "name", None);
        }
        self.found
    }
}

fn xquery(source: &Source) -> Vec<Definition> {
    let text = source.text.as_str();
    let slice = |range: &Range<usize>| text.get(range.clone()).unwrap_or_default().to_owned();
    let mut found = Vec::new();
    // They are the same everywhere, and finding them takes the whole text.
    let prefixes: HashMap<String, String> = prefixes(source, None).into_iter().rev().collect();
    let key = |name: &str, default: &str| key_with(|prefix| prefixes.get(prefix).cloned(), name, default);
    for declaration in query::declarations(text) {
        let name = slice(&declaration.name);
        let kind = if declaration.is_function { Kind::Function } else { Kind::Variable };
        let sign = if declaration.is_function { "" } else { "$" };
        for param in &declaration.params {
            let name = slice(param);
            found.push(Definition {
                kind: Kind::Variable,
                key: key(&name, ""),
                detail: format!("${name}"),
                range: param.clone(),
                name: param.clone(),
                scope: Some(declaration.range.clone()),
                is_public: false,
            });
        }
        found.push(Definition {
            kind,
            key: key(&name, if declaration.is_function { FN } else { "" }),
            range: declaration.range,
            name: declaration.name,
            scope: None,
            is_public: false,
            detail: format!("{sign}{}", slice(&declaration.head)),
        });
    }
    found
}

/// What a name at a place refers to.
#[derive(Debug)]
pub(crate) struct Target {
    pub kind: Kind,
    pub key: String,
    /// Where the name is.
    pub range: Range<usize>,
    /// Where the expression binds it, for variables.
    pub bound: Option<Range<usize>>,
    /// The element that gives a value to a parameter of a template with this name.
    pub gives: Option<usize>,
}

/// The name at an offset and what it can refer to.
pub(crate) fn target(source: &Source, offset: usize) -> Option<Target> {
    let text = source.text.as_str();
    // One can also point to the `$` of a variable.
    let offset = if text.get(offset..).is_some_and(|rest| rest.starts_with('$')) { offset + 1 } else { offset };
    let range = name_at(text, offset);
    if range.is_empty() {
        return None;
    }
    let name = text.get(range.clone())?;
    let before = text.get(..range.start).unwrap_or_default();
    // `Q{uri}` in front of it is its namespace.
    let braced = before.strip_suffix('}').and_then(|rest| {
        let (start, uri) = rest.rsplit_once("Q{")?;
        (!uri.contains(['{', '}'])).then_some((start, uri))
    });
    let before = braced.map_or(before, |(start, _)| start);
    let scan = &source.scan;
    let (element, expression, attribute) = match scan.place(offset) {
        _ if source.language == Language::XQuery => (None, query::part_at(text, offset)..text.len(), ""),
        Place::Value(element, attribute) => {
            let attribute = scan.elements.get(element)?.attributes.get(attribute)?;
            (Some(element), attribute.value.clone(), scan.slice(&attribute.name))
        }
        Place::Content(Some(element)) => (Some(element), scan.text_around(element, offset), ""),
        _ => return None,
    };
    let local = element.map_or("", |e| split(scan.name(e)).1);
    let mut bound = None;
    let gives = element.filter(|e| attribute == "name" && local == "with-param" && scan.expanded(*e).0 == XSL);
    let (kind, default) = match element.and_then(|e| reference_in(source, e, attribute)) {
        _ if gives.is_some() => (Kind::Variable, String::new()),
        Some(kind) => (kind, default_namespace(source, element?)),
        None if matches!(source.language, Language::Xsd | Language::Xml | Language::Entity) => return None,
        None if before.ends_with('$') => {
            // It is something else in a string or in text.
            let inner = &source.without_markup(&expression);
            let at = range.start.checked_sub(expression.start)?;
            let form = form_at(source, element, attribute, (inner, at))?;
            let variables = Variables::new(inner, form);
            variables.name_at(at)?;
            let place = variables.binding(inner, at);
            bound = place.map(|r| expression.start + r.start..expression.start + r.end);
            (Kind::Variable, String::new())
        }
        None if begins_argument(before, &["key"]) => (Kind::Key, String::new()),
        None if begins_argument(before, &["accumulator-before", "accumulator-after"]) => {
            (Kind::Accumulator, String::new())
        }
        None => {
            let after = text.get(range.end..).unwrap_or_default().trim_start();
            if !after.starts_with(['(', '#']) {
                return None;
            }
            (Kind::Function, FN.to_owned())
        }
    };
    // A colon at the end belongs to `:=`.
    let name = name.trim_end_matches(':');
    let key = match braced {
        Some((_, uri)) => {
            let uri = unescape(uri).0.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            format!("{{{uri}}}{name}")
        }
        None => key(source, element, name, &default),
    };
    Some(Target { kind, key, range: range.start..range.start + name.len(), bound, gives })
}

/// Whether the text ends with a call of one of the functions that has a string as its first argument.
fn begins_argument(text: &str, functions: &[&str]) -> bool {
    let quoted = ["'", "\"", "&quot;", "&apos;"].iter().find_map(|quote| text.strip_suffix(quote));
    let call = quoted.and_then(|text| text.trim_end().strip_suffix('(')).map(str::trim_end);
    call.is_some_and(|text| {
        functions.iter().any(|name| {
            let before = text.strip_suffix(name).map(|rest| rest.strip_suffix("fn:").unwrap_or(rest));
            before.is_some_and(|rest| !rest.ends_with(|c| is_name_char(c) || c == '$'))
        })
    })
}

/// The references in a schema to what it defines itself or with others.
pub(crate) fn references(source: &Source) -> Vec<Target> {
    let scan = &source.scan;
    let mut found = Vec::new();
    for (index, element) in scan.elements.iter().enumerate().filter(|_| source.language == Language::Xsd) {
        // Annotations can have anything.
        if scan.expanded(index).0 != XSD {
            continue;
        }
        for attribute in &element.attributes {
            let name = scan.slice(&attribute.name);
            let local = split(scan.name(index)).1;
            let Some(kind) = reference(source.language, local, name).filter(|_| name != "name") else { continue };
            let default = default_namespace(source, index);
            let (start, text) = (attribute.value.start, scan.slice(&attribute.value));
            let mut end = 0;
            for word in text.split_ascii_whitespace() {
                // Another word can start in the same way.
                end += text.get(end..).and_then(|rest| rest.find(word)).unwrap_or(0);
                let place = end..end + word.len();
                end = place.end;
                let key = key(source, Some(index), word, &default);
                let is_built_in = key.strip_prefix('{').and_then(|k| k.split_once('}'));
                if is_built_in.is_some_and(|(uri, name)| uri == XSD && super::complete::is_type(name)) {
                    continue;
                }
                let from = start + place.start;
                found.push(Target { kind, key, range: from..start + place.end, bound: None, gives: None });
            }
        }
    }
    found
}

/// The name of an attribute that XSLT knows: of its own elements, or with its namespace in others.
pub(crate) fn known_attribute<'a>(source: &Source, element: usize, name: &'a str) -> Option<&'a str> {
    let is_own = source.scan.expanded(element).0 == XSL;
    match split(name) {
        ("", local) => is_own.then_some(local),
        (prefix, local) => {
            (!is_own && source.scan.namespace(Some(element), prefix).as_deref() == Some(XSL)).then_some(local)
        }
    }
}

/// What the value of an attribute of this element names, if it is not an expression.
pub(crate) fn reference_in(source: &Source, element: usize, attribute: &str) -> Option<Kind> {
    let (uri, local) = source.scan.expanded(element);
    match source.language {
        Language::Xslt => {
            let attribute = known_attribute(source, element, attribute)?;
            reference(Language::Xslt, if uri == XSL { local } else { "" }, attribute)
        }
        language => reference(language, local, attribute).filter(|_| matches!(uri.as_str(), XSL | SCH | XSD)),
    }
}

/// What the value of an attribute names, if it is not an expression.
fn reference(language: Language, element: &str, attribute: &str) -> Option<Kind> {
    let kind = match (language, element, attribute) {
        (Language::Xslt, "template" | "call-template", "name") => Kind::Template,
        (Language::Xslt, _, "mode" | "default-mode") | (Language::Xslt, "mode", "name") => Kind::Mode,
        (Language::Xslt, _, "use-attribute-sets") | (Language::Xslt, "attribute-set", "name") => Kind::AttributeSet,
        (Language::Xslt, _, "use-accumulators") | (Language::Xslt, "accumulator", "name") => Kind::Accumulator,
        (Language::Xslt | Language::Schematron, "function", "name") => Kind::Function,
        (Language::Xslt | Language::Schematron, "key", "name") => Kind::Key,
        (Language::Xslt, "variable" | "param", "name") | (Language::Schematron, "let", "name") => Kind::Variable,
        (Language::Schematron, "pattern" | "group", "is-a" | "id") | (Language::Schematron, "active", "pattern") => {
            Kind::Pattern
        }
        (Language::Schematron, "extends", "rule") | (Language::Schematron, "rule", "id") => Kind::Rule,
        (Language::Schematron, "schema", "defaultPhase") | (Language::Schematron, "phase", "id") => Kind::Phase,
        (Language::Schematron, _, "diagnostics") | (Language::Schematron, "diagnostic", "id") => Kind::Diagnostic,
        (Language::Schematron, _, "properties") | (Language::Schematron, "property", "id") => Kind::Property,
        (Language::Xsd, _, "type" | "base" | "itemType" | "memberTypes") => Kind::Type,
        (Language::Xsd, "complexType" | "simpleType", "name") => Kind::Type,
        (Language::Xsd, "element", "ref" | "substitutionGroup" | "name") => Kind::Element,
        (Language::Xsd, "attribute", "ref" | "name") => Kind::Attribute,
        (Language::Xsd, "group", "ref" | "name") => Kind::Group,
        (Language::Xsd, "attributeGroup", "ref" | "name") | (Language::Xsd, "schema", "defaultAttributes") => {
            Kind::AttributeGroup
        }
        (Language::Xsd, _, "refer") | (Language::Xsd, "key" | "unique" | "keyref", "ref") => Kind::Constraint,
        _ => return None,
    };
    Some(kind)
}

/// Where a target is defined: the documents are those of the program, and the first is that with the name.
pub(crate) fn find(target: &Target, program: &Program) -> Vec<(usize, Definition)> {
    let Some(source) = program.parts.first() else { return Vec::new() };
    let offset = target.range.start;
    let local = target.key.rsplit('}').next().unwrap_or_default();
    if let Some(range) = target.bound.clone() {
        let detail = format!("${}", source.text.as_str().get(range.clone()).unwrap_or_default());
        let (key, name) = (target.key.clone(), range.clone());
        let kind = Kind::Variable;
        return vec![(0, Definition { kind, key, range, name, scope: None, is_public: false, detail })];
    }
    if let Some(element) = target.gives {
        return parameters(target, element, program);
    }
    let mut global = Vec::new();
    let mut inner: Option<Definition> = None;
    for (i, definition) in program.definitions(target.kind) {
        let is_itself = i == 0 && definition.name.contains(&offset);
        match &definition.scope {
            _ if definition.key != target.key => {
                // Schemas without namespace take that of the one that includes them.
                if source.language == Language::Xsd && definition.key == format!("{{}}{local}") {
                    global.push((i, definition));
                }
            }
            None => global.push((i, definition)),
            Some(_) if i == 0 && (definition.is_known_at(offset, source) || is_itself) => inner = Some(definition),
            Some(_) => {}
        }
    }
    match inner {
        Some(definition) => vec![(0, definition)],
        None => global,
    }
}

/// The parameters of templates that `xsl:with-param` can give a value to.
fn parameters(target: &Target, element: usize, program: &Program) -> Vec<(usize, Definition)> {
    let Some(source) = program.parts.first() else { return Vec::new() };
    let above = |element: usize| source.scan.elements.get(element).and_then(|e| e.parent);
    let call = above(element);
    let kind = call.map_or("", |call| split(source.scan.name(call)).1);
    if kind == "next-iteration" {
        return parameters_of_loop(target, call, source);
    }
    // In `xsl:evaluate`, they are the variables of an expression that is not known.
    if kind == "evaluate" {
        return Vec::new();
    }
    let is_call = kind == "call-template";
    let template = call.filter(|_| is_call).and_then(|call| {
        let name = source.scan.value(call, "name")?;
        Some(key(source, Some(call), name.trim(), ""))
    });
    if is_call && template.is_none() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (i, source) in program.parts.iter().enumerate().filter(|(_, source)| source.language == Language::Xslt) {
        let scan = &source.scan;
        for definition in definitions(source).into_iter().filter(|d| d.kind == Kind::Variable && d.key == target.key) {
            let place = scan.elements.binary_search_by_key(&definition.range.start, |e| e.start).ok();
            let Some(param) = place.filter(|i| scan.expanded(*i) == (XSL.to_owned(), "param")) else { continue };
            let Some(owner) = scan.elements.get(param).and_then(|e| e.parent) else { continue };
            let named = scan.value(owner, "name").map(|name| key(source, Some(owner), name.trim(), ""));
            let is_meant = match &template {
                Some(template) => named.as_ref() == Some(template),
                None => scan.attribute(owner, "match").is_some(),
            };
            if scan.expanded(owner) == (XSL.to_owned(), "template") && is_meant {
                found.push((i, definition));
            }
        }
    }
    found
}

/// The parameters of the nearest `xsl:iterate` around `xsl:next-iteration`.
fn parameters_of_loop(target: &Target, call: Option<usize>, source: &Rc<Source>) -> Vec<(usize, Definition)> {
    let scan = &source.scan;
    let above = |element: &usize| scan.elements.get(*element).and_then(|e| e.parent);
    let around = std::iter::successors(call, above).find(|e| scan.expanded(*e) == (XSL.to_owned(), "iterate"));
    let is_meant = |definition: &Definition| {
        let place = scan.elements.binary_search_by_key(&definition.range.start, |e| e.start).ok();
        place.is_some_and(|i| scan.expanded(i) == (XSL.to_owned(), "param") && above(&i) == around)
    };
    let own = definitions(source).into_iter().filter(|d| d.kind == Kind::Variable && d.key == target.key);
    own.filter(|d| around.is_some() && is_meant(d)).map(|definition| (0, definition)).collect()
}

/// The names of the packages that a stylesheet uses.
pub(crate) fn used_packages(source: &Source) -> impl Iterator<Item = String> + '_ {
    let scan = &source.scan;
    let is_use = |i: &usize| source.language == Language::Xslt && scan.expanded(*i) == (XSL.to_owned(), "use-package");
    (0..scan.elements.len()).filter(is_use).filter_map(|i| Some(scan.value(i, "name")?.trim().to_owned()))
}

/// The document that a reference at an offset leads to.
pub(crate) fn linked(source: &Source, offset: usize) -> Option<String> {
    if source.language == Language::XQuery {
        let text = source.text.as_str();
        let quoted = |c: char| matches!(c, '"' | '\'' | '\n');
        let start = text.get(..offset)?.rfind(quoted)? + 1;
        let end = offset + text.get(offset..)?.find(quoted)?;
        return resolved(&source.uri, text.get(start..end)?).filter(|uri| source.parts.contains(uri));
    }
    let Place::Value(element, attribute) = source.scan.place(offset) else { return None };
    let attribute = source.scan.elements.get(element)?.attributes.get(attribute)?;
    let name = split(source.scan.slice(&attribute.name)).1;
    if !matches!(name, "href" | "schemaLocation" | "noNamespaceSchemaLocation") {
        return None;
    }
    // Other locations can be pairs of namespaces and files.
    let value = source.scan.slice(&attribute.value);
    // What a template yields is not known.
    if source.language == Language::Xslt && value.contains('{') {
        return None;
    }
    let at = offset - attribute.value.start;
    let start = value.get(..at)?.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let end = value.get(at..)?.find(char::is_whitespace).map_or(value.len(), |i| at + i);
    resolved(&source.uri, value.get(start..end)?)
}

/// The outline of a document.
pub(crate) fn symbols(source: &Source) -> Json {
    let scan = &source.scan;
    let list = match source.language {
        Language::Xslt => {
            let mut list = Vec::new();
            let mut open: Vec<usize> = scan.root().into_iter().collect();
            while let Some(parent) = open.pop() {
                for index in scan.children(Some(parent)).filter(|i| scan.expanded(*i).0 == XSL) {
                    match split(scan.name(index)).1 {
                        "use-package" | "override" => open.push(index),
                        _ => list.extend(declaration(source, index)),
                    }
                }
            }
            list
        }
        Language::Schematron => scan.children(scan.root()).filter_map(|index| rules(source, index, 0)).collect(),
        Language::Xsd | Language::XQuery => {
            let all = definitions(source).into_iter().filter(|d| d.scope.is_none());
            all.map(|d| symbol(source, &d.detail, d.kind.symbol(), &d.range, &d.name, Vec::new())).collect()
        }
        Language::Xml | Language::Entity => Vec::new(),
    };
    Json::List(list)
}

fn symbol(
    source: &Source,
    name: &str,
    kind: usize,
    range: &Range<usize>,
    selection: &Range<usize>,
    children: Vec<Json>,
) -> Json {
    Json::map([
        ("name", name.into()),
        ("kind", kind.into()),
        ("range", source.text.range(range)),
        ("selectionRange", source.text.range(selection)),
        ("children", Json::List(children)),
    ])
}

/// The symbol of a declaration in a stylesheet.
fn declaration(source: &Source, index: usize) -> Option<Json> {
    let scan = &source.scan;
    let local = split(scan.name(index)).1;
    let (attribute, kind) = match local {
        "template" if scan.attribute(index, "match").is_none() => ("name", Kind::Template),
        "template" => ("match", Kind::Template),
        "function" => ("name", Kind::Function),
        "variable" | "param" => ("name", Kind::Variable),
        "mode" => ("name", Kind::Mode),
        "key" => ("name", Kind::Key),
        "include" | "import" => ("href", Kind::Group),
        "attribute-set" | "accumulator" | "character-map" | "decimal-format" => ("name", Kind::AttributeSet),
        _ => return None,
    };
    let value = scan.value(index, attribute).filter(|value| !value.trim().is_empty());
    let mut name = match (local, value) {
        ("variable" | "param", Some(name)) => format!("${name}"),
        ("function", Some(name)) => name,
        // Editors do not take a name that is empty.
        (_, value) => format!("{local} {}", value.unwrap_or_default()).trim_end().to_owned(),
    };
    if let Some(mode) = scan.value(index, "mode").filter(|_| local == "template") {
        name.push_str(&format!(" ({mode})"));
    }
    let element = scan.elements.get(index)?;
    let selection = scan.attribute(index, attribute).map_or(&element.name, |a| &a.value);
    Some(symbol(source, &name, kind.symbol(), &(element.start..element.end), selection, Vec::new()))
}

/// The symbol of a pattern with its rules, or of another element at the top.
fn rules(source: &Source, index: usize, depth: usize) -> Option<Json> {
    let scan = &source.scan;
    let local = split(scan.name(index)).1;
    let (attributes, kind): (&[&str], Kind) = match local {
        "pattern" | "group" => (&["id", "is-a"], Kind::Pattern),
        "rule" => (&["context", "id"], Kind::Rule),
        "phase" => (&["id"], Kind::Phase),
        "let" => (&["name"], Kind::Variable),
        "assert" | "report" => (&["id", "test"], Kind::Property),
        "function" if depth == 0 => (&["name"], Kind::Function),
        _ => return None,
    };
    let found = attributes.iter().find_map(|a| scan.attribute(index, a));
    let mut name = local.to_owned();
    if let Some(attribute) = found {
        name.push(' ');
        name.push_str(&super::scan::unescape(scan.slice(&attribute.value)).0);
    }
    let children = match local {
        "pattern" | "group" | "rule" if depth < 3 => {
            scan.children(Some(index)).filter_map(|i| rules(source, i, depth + 1)).collect()
        }
        _ => Vec::new(),
    };
    let element = scan.elements.get(index)?;
    let selection = found.map_or(&element.name, |a| &a.value);
    Some(symbol(source, &name, kind.symbol(), &(element.start..element.end), selection, children))
}
