//! What can be written at a place, and what is known about what is there.

use std::collections::HashSet;
use std::ops::Range;

use nimloth::editor::{self, FunctionSignature, is_name_char, vocabulary};

use super::json::Json;
use super::names::{self, Definition, FN, Kind, Program, Target};
use super::project::{Language, SCH, Source, XSD, XSL};
use super::scan::Place;
use super::scopes::{Form, Variables};
use super::text::name_at;

/// The elements of Schematron: what they can contain, and their attributes. Expressions have `=` after the name.
const SCHEMATRON: &[(&str, &str, &str)] = &[
    (
        "schema",
        "title ns let phase pattern group param diagnostics properties p include",
        "id schemaVersion schematronEdition defaultPhase queryBinding",
    ),
    ("title", "dir", ""),
    ("ns", "", "prefix uri"),
    ("let", "", "name value= as"),
    ("phase", "active let p", "id from= when="),
    ("active", "dir emph span", "pattern"),
    ("pattern", "title p rule let param include", "id abstract is-a documents= role"),
    ("group", "title p rule let param include", "id abstract is-a documents= role"),
    ("param", "", "name value"),
    ("rule", "let assert report extends include p", "id context= abstract flag role subject= visit-each="),
    ("extends", "", "rule href"),
    ("assert", "name value-of emph dir span", "id test= flag role subject= severity diagnostics properties"),
    ("report", "name value-of emph dir span", "id test= flag role subject= severity diagnostics properties"),
    ("name", "", "path="),
    ("value-of", "", "select="),
    ("diagnostics", "diagnostic include", ""),
    ("diagnostic", "value-of emph dir span", "id role"),
    ("properties", "property", ""),
    ("property", "name value-of emph dir span", "id role scheme"),
    ("include", "", "href"),
    ("p", "dir emph span", "id class"),
    ("dir", "", "value"),
    ("span", "", "class"),
    ("emph", "", ""),
];

const PARTICLES: &str = "element group choice sequence all any";
const FACETS: &str = "simpleType minExclusive minInclusive maxExclusive maxInclusive totalDigits fractionDigits length \
                      minLength maxLength enumeration whiteSpace pattern assertion explicitTimezone";
const OF_TYPES: &str = "attribute attributeGroup anyAttribute assert openContent";
const COMPONENTS: &str = "simpleType complexType group attributeGroup element attribute notation";
const OCCURS: &str = "minOccurs maxOccurs";

/// The same for XML Schema, in parts. Every element can have `annotation` and `id`.
const SCHEMAS: &[(&str, &[&str], &[&str])] = &[
    (
        "schema",
        &["include import redefine override defaultOpenContent", COMPONENTS],
        &[
            "targetNamespace version elementFormDefault attributeFormDefault blockDefault finalDefault defaultAttributes \
           xpathDefaultNamespace",
        ],
    ),
    ("include", &[], &["schemaLocation"]),
    ("import", &[], &["namespace schemaLocation"]),
    ("redefine", &["simpleType complexType group attributeGroup"], &["schemaLocation"]),
    ("override", &[COMPONENTS], &["schemaLocation"]),
    (
        "element",
        &["simpleType complexType alternative unique key keyref"],
        &["name ref type substitutionGroup default fixed nillable abstract final block form targetNamespace", OCCURS],
    ),
    ("alternative", &["simpleType complexType"], &["test type xpathDefaultNamespace"]),
    ("attribute", &["simpleType"], &["name ref type use default fixed form targetNamespace inheritable"]),
    (
        "complexType",
        &["simpleContent complexContent", PARTICLES, OF_TYPES],
        &["name mixed abstract final block defaultAttributesApply"],
    ),
    ("simpleContent", &["restriction extension"], &[]),
    ("complexContent", &["restriction extension"], &["mixed"]),
    ("restriction", &[FACETS, PARTICLES, OF_TYPES], &["base"]),
    ("extension", &[PARTICLES, OF_TYPES], &["base"]),
    ("simpleType", &["restriction list union"], &["name final"]),
    ("list", &["simpleType"], &["itemType"]),
    ("union", &["simpleType"], &["memberTypes"]),
    ("group", &["all choice sequence"], &["name ref", OCCURS]),
    ("attributeGroup", &["attribute attributeGroup anyAttribute"], &["name ref"]),
    ("sequence", &[PARTICLES], &[OCCURS]),
    ("choice", &[PARTICLES], &[OCCURS]),
    ("all", &["element any group"], &[OCCURS]),
    ("any", &[], &["namespace processContents notNamespace notQName", OCCURS]),
    ("anyAttribute", &[], &["namespace processContents notNamespace notQName"]),
    ("openContent", &["any"], &["mode"]),
    ("defaultOpenContent", &["any"], &["appliesToEmpty mode"]),
    ("assert", &[], &["test xpathDefaultNamespace"]),
    ("assertion", &[], &["test xpathDefaultNamespace"]),
    ("unique", &["selector field"], &["name ref"]),
    ("key", &["selector field"], &["name ref"]),
    ("keyref", &["selector field"], &["name ref refer"]),
    ("selector", &[], &["xpath xpathDefaultNamespace"]),
    ("field", &[], &["xpath xpathDefaultNamespace"]),
    ("notation", &[], &["name public system"]),
    ("annotation", &["documentation appinfo"], &[]),
    ("documentation", &[], &["source"]),
    ("appinfo", &[], &["source"]),
];

/// The facets have the same attributes.
const FACET: (&str, &[&str], &[&str]) = ("", &[], &["value fixed"]);

const TYPES: &str = "string boolean decimal integer date dateTime time duration double float anyURI QName anyType \
                     anySimpleType anyAtomicType normalizedString token language Name NCName NMTOKEN NMTOKENS ID IDREF \
                     IDREFS ENTITY base64Binary hexBinary long int short byte nonNegativeInteger positiveInteger \
                     nonPositiveInteger negativeInteger unsignedLong unsignedInt unsignedShort unsignedByte gYear \
                     gYearMonth gMonth gMonthDay gDay dateTimeStamp dayTimeDuration yearMonthDuration";

/// Whether there is a built-in type of this name.
pub(crate) fn is_type(name: &str) -> bool {
    matches!(name, "ENTITIES" | "NOTATION" | "error") || TYPES.split_ascii_whitespace().any(|known| known == name)
}

/// Values of attributes that are the same for all elements of a language.
fn fixed_values(language: Language, attribute: &str) -> &'static str {
    match (language, attribute) {
        (Language::Schematron, "abstract") => "true false",
        (Language::Schematron, "queryBinding") => "xslt2 xslt3 xslt xpath2 xpath3 xpath31",
        (Language::Schematron, "defaultPhase") => "#ALL",
        (Language::Schematron, "pattern") => "#ALL",
        (Language::Schematron, "role" | "severity") => "error warning info fatal",
        (Language::Xsd, "elementFormDefault" | "attributeFormDefault" | "form") => "qualified unqualified",
        (Language::Xsd, "use") => "optional required prohibited",
        (Language::Xsd, "processContents") => "strict lax skip",
        (Language::Xsd, "nillable" | "abstract" | "mixed" | "inheritable" | "defaultAttributesApply") => "true false",
        (Language::Xsd, "maxOccurs") => "unbounded 0 1",
        (Language::Xsd, "minOccurs") => "0 1",
        (Language::Xsd, "namespace") => "##any ##other ##local ##targetNamespace",
        (Language::Xsd, "final" | "block" | "finalDefault" | "blockDefault") => "#all extension restriction",
        _ => "",
    }
}

fn schema_element(name: &str) -> Option<(Vec<&'static str>, Vec<&'static str>)> {
    let facet = || FACETS.split_ascii_whitespace().any(|f| f == name).then_some(&FACET);
    let (_, children, attributes) = SCHEMAS.iter().find(|(known, ..)| *known == name).or_else(facet)?;
    let words =
        |parts: &[&'static str], more| parts.iter().flat_map(|p| p.split_ascii_whitespace()).chain(more).collect();
    Some((words(children, Some("annotation")), words(attributes, Some("id"))))
}

/// The functions that a document can call without declaring them.
/// Whether there is nothing between the first parentheses in what is shown about a function.
fn has_no_parameters(detail: &str) -> bool {
    detail.split_once('(').is_some_and(|(_, rest)| rest.trim_start().starts_with(')'))
}

fn built_in(language: Language) -> Vec<FunctionSignature> {
    if language == Language::Xslt { vocabulary::functions() } else { editor::functions() }
}

/// Collects proposals for a range of the text.
struct Proposals<'a> {
    source: &'a Source,
    /// Its first document is `source`.
    program: &'a Program,
    has_snippets: bool,
    range: Range<usize>,
    known: HashSet<String>,
    items: Vec<Json>,
}

/// Proposes what can be at an offset.
pub(crate) fn complete(program: &Program, offset: usize, has_snippets: bool) -> Json {
    let Some(source) = program.parts.first() else { return Json::List(Vec::new()) };
    let text = source.text.as_str();
    let range = name_at(text, offset).start..offset;
    let mut proposals = Proposals { source, program, has_snippets, range, known: HashSet::new(), items: Vec::new() };
    if source.language == Language::XQuery {
        proposals.expression(None, 0..text.len(), offset, Form::Query);
        return Json::List(proposals.items);
    }
    match source.scan.place(offset) {
        Place::ElementName(element) => {
            let parent = source.scan.elements.get(element).and_then(|e| e.parent);
            proposals.elements(parent);
        }
        Place::EndTag(element) => {
            let name = source.scan.name(element);
            let is_closed =
                text.get(name_at(text, offset).end..).is_some_and(|rest| rest.trim_start().starts_with('>'));
            proposals.add(name, if is_closed { name.to_owned() } else { format!("{name}>") }, 10, "");
        }
        Place::AttributeName(element) => proposals.attributes(element),
        Place::Value(element, attribute) => proposals.value(element, attribute, offset),
        Place::Content(Some(element)) => {
            if source.language == Language::Xslt {
                proposals.expression(Some(element), source.scan.text_around(element, offset), offset, Form::Template);
            }
        }
        Place::Content(None) | Place::Other => {}
    }
    Json::List(proposals.items)
}

impl Proposals<'_> {
    fn add(&mut self, label: &str, text: String, kind: usize, detail: &str) {
        if !self.known.insert(label.to_owned()) {
            return;
        }
        let is_snippet = text.contains("$0") || text.contains("$1");
        let edit = Json::map([("range", self.source.text.range(&self.range)), ("newText", text.into())]);
        let mut entries = vec![
            ("label".to_owned(), Json::from(label)),
            ("kind".to_owned(), kind.into()),
            ("filterText".to_owned(), label.into()),
            ("textEdit".to_owned(), edit),
        ];
        if !detail.is_empty() {
            entries.push(("detail".to_owned(), detail.into()));
        }
        if is_snippet {
            entries.push(("insertTextFormat".to_owned(), 2_usize.into()));
        }
        self.items.push(Json::Map(entries));
    }

    fn elements(&mut self, parent: Option<usize>) {
        let scan = &self.source.scan;
        let language = self.source.language;
        let uri = match language {
            Language::Xslt => XSL,
            Language::Schematron => SCH,
            Language::Xsd => XSD,
            _ => return,
        };
        // Elements of the result are in the content of others.
        let outer = parent.map(|p| scan.expanded(p));
        let outer = outer.map(|(namespace, local)| if namespace == uri { local } else { "" });
        let names: Vec<&str> = match (language, outer) {
            (Language::Xslt, None) => vec!["stylesheet", "transform", "package"],
            (Language::Xslt, Some("")) => vocabulary::children("if"),
            (Language::Xslt, Some(outer)) => vocabulary::children(outer),
            (_, None) => vec!["schema"],
            (Language::Schematron, Some(outer)) => {
                let found = SCHEMATRON.iter().find(|(name, ..)| *name == outer);
                found.map(|(_, children, _)| children.split_ascii_whitespace().collect()).unwrap_or_default()
            }
            (_, Some(outer)) => schema_element(outer).map(|(children, _)| children).unwrap_or_default(),
        };
        let mut prefixes = scan.prefixes(parent);
        if scan.namespace(parent, "").as_deref() == Some(uri) {
            prefixes.insert(0, (String::new(), uri.to_owned()));
        }
        let Some((prefix, _)) = prefixes.into_iter().find(|(_, known)| known == uri) else { return };
        for name in names {
            let name = if prefix.is_empty() { name.to_owned() } else { format!("{prefix}:{name}") };
            self.add(&name, name.clone(), 10, "");
        }
    }

    fn attributes(&mut self, element: usize) {
        let scan = &self.source.scan;
        let (uri, local) = scan.expanded(element);
        let mut names: Vec<(&str, &str)> = Vec::new();
        match uri.as_str() {
            XSL => {
                for attribute in vocabulary::attributes(local) {
                    names.push((attribute.name, if attribute.is_required { "required" } else { "" }));
                }
                names.extend(vocabulary::STANDARD.iter().map(|name| (*name, "")));
            }
            SCH => {
                let found = SCHEMATRON.iter().find(|(name, ..)| *name == local);
                let all = found.map_or("", |(_, _, attributes)| attributes).split_ascii_whitespace();
                names.extend(all.map(|name| (name.trim_end_matches('='), "")));
            }
            XSD => names.extend(schema_element(local).into_iter().flat_map(|(_, all)| all).map(|name| (name, ""))),
            _ => return,
        }
        let rest = self.source.text.as_str().get(self.range.end..).unwrap_or_default();
        let has_value = rest.trim_start_matches(is_name_char).trim_start().starts_with('=');
        let current = self.range.clone();
        let has = |name: &str| scan.attribute(element, name).is_some_and(|a| a.name.start != current.start);
        names.retain(|(name, _)| !has(name));
        for (name, detail) in names {
            let text = if self.has_snippets && !has_value { format!("{name}=\"$1\"$0") } else { name.to_owned() };
            self.add(name, text, 10, detail);
        }
    }

    fn value(&mut self, element: usize, attribute: usize, offset: usize) {
        let scan = &self.source.scan;
        let language = self.source.language;
        let Some(attribute) = scan.elements.get(element).and_then(|e| e.attributes.get(attribute)) else { return };
        let (uri, local) = scan.expanded(element);
        let name = scan.slice(&attribute.name);
        let value = attribute.value.clone();
        let before = scan.text.get(value.start..offset).unwrap_or_default();
        let word = before.rfind(char::is_whitespace).map_or(value.start, |i| value.start + i + 1);
        if let Some(kind) = names::reference_in(self.source, element, name) {
            self.range = word..offset;
            if kind == Kind::Type {
                let prefix = scan.prefixes(Some(element)).into_iter().find(|(_, uri)| uri == XSD).map(|(p, _)| p);
                for name in TYPES.split_ascii_whitespace() {
                    let name = prefix.as_ref().map_or_else(|| name.to_owned(), |p| format!("{p}:{name}"));
                    self.add(&name, name.clone(), 7, "");
                }
            }
            if !matches!(name, "name" | "id") || local == "call-template" {
                self.definitions(kind, Some(element));
            }
            self.words(fixed_values(language, name));
            return;
        }
        if uri == XSL {
            let known = vocabulary::attributes(local).into_iter().find(|a| a.name == name);
            let Some(known) = known else {
                if name == "expand-text" {
                    self.range = word..offset;
                    self.words("yes no");
                } else {
                    let place = (scan.slice(&value), start_of(&scan.text, offset).0.saturating_sub(value.start));
                    if let Some(form) = form_at(self.source, Some(element), name, place) {
                        self.expression(Some(element), value, offset, form);
                    }
                }
                return;
            };
            let (start, _) = start_of(&scan.text, offset);
            let in_braces = known.is_template
                && Variables::new(scan.slice(&value), Form::Template).is_code(start.saturating_sub(value.start));
            if matches!(known.kind, "expression" | "pattern") || in_braces {
                let form = if in_braces { Form::Template } else { Form::Expression };
                self.expression(Some(element), value, offset, form);
            } else if known.kind == "b" {
                self.range = word..offset;
                self.words("yes no");
            } else if known.kind.contains('|') {
                self.range = word..offset;
                known.kind.split('|').for_each(|value| self.words(value));
            } else if known.kind == "type" {
                let prefix = scan.prefixes(Some(element)).into_iter().find(|(_, uri)| uri == XSD).map(|(p, _)| p);
                for name in TYPES.split_ascii_whitespace() {
                    prefix.iter().for_each(|p| self.add(&format!("{p}:{name}"), format!("{p}:{name}"), 7, ""));
                }
                self.words("item() node() element() attribute() document-node() text() map(*) array(*) function(*)");
            } else {
                self.range = word..offset;
                self.words(match (known.kind, name) {
                    ("method", _) => "xml html xhtml text json adaptive",
                    ("standalone", _) => "yes no omit",
                    ("form", _) => "NFC NFD NFKC NFKD fully-normalized none",
                    ("typed", _) => "yes no strict lax unspecified",
                    (_, "streamability") => {
                        "unclassified absorbing inspection filter shallow-descent deep-descent ascent"
                    }
                    _ => "",
                });
            }
            return;
        }
        if uri == SCH {
            let expression = format!("{name}=");
            let found = SCHEMATRON.iter().find(|(known, ..)| *known == local);
            if found.is_some_and(|(_, _, all)| all.split_ascii_whitespace().any(|a| a == expression)) {
                self.expression(Some(element), value, offset, Form::Expression);
                return;
            }
        }
        // Attributes of elements in the result can have expressions in braces.
        if language == Language::Xslt && uri != XSL {
            if let Some(form) = form(self.source, Some(element), name) {
                self.expression(Some(element), value, offset, form);
            }
        } else if matches!(uri.as_str(), SCH | XSD) {
            self.range = word..offset;
            self.words(match (local, name) {
                ("whiteSpace", "value") if uri == XSD => "preserve replace collapse",
                ("explicitTimezone", "value") if uri == XSD => "optional required prohibited",
                ("openContent", "mode") if uri == XSD => "none interleave suffix",
                ("defaultOpenContent", "mode") if uri == XSD => "interleave suffix",
                _ => fixed_values(language, name),
            });
        }
    }

    fn words(&mut self, words: &str) {
        words.split_ascii_whitespace().for_each(|word| self.add(word, word.to_owned(), 12, ""));
    }

    /// What is defined in the program and known at the place.
    fn definitions(&mut self, kind: Kind, element: Option<usize>) {
        let offset = self.range.end;
        let prefixes = names::prefixes(self.source, element);
        for (i, definition) in self.program.definitions(kind) {
            if definition.scope.is_none() || i == 0 && definition.is_known_at(offset, self.source) {
                if let Some(name) = self.written(&definition, &prefixes) {
                    self.named(&name, &definition);
                }
            }
        }
    }

    fn named(&mut self, name: &str, definition: &Definition) {
        let kind = definition.kind.completion();
        match definition.kind {
            Kind::Variable => self.add(&format!("${name}"), format!("${name}"), kind, &definition.detail),
            Kind::Function => self.function(name, kind, &definition.detail, has_no_parameters(&definition.detail)),
            _ => self.add(name, name.to_owned(), kind, &definition.detail),
        }
    }

    fn function(&mut self, name: &str, kind: usize, detail: &str, is_empty: bool) {
        let rest = self.source.text.as_str().get(self.range.end..).unwrap_or_default();
        let is_call = rest.trim_start_matches(is_name_char).starts_with('(');
        let text = match (self.has_snippets && !is_call, is_empty) {
            (false, _) => name.to_owned(),
            (true, true) => format!("{name}()$0"),
            (true, false) => format!("{name}($1)$0"),
        };
        self.add(name, text, kind, detail);
    }

    /// The name with the prefixes of this document.
    fn written(&self, definition: &Definition, prefixes: &[(String, String)]) -> Option<String> {
        let (uri, local) = definition.key.strip_prefix('{')?.rsplit_once('}')?;
        let is_default = self.source.language == Language::Xsd
            && self.source.scan.namespace(Some(0), "").as_deref().unwrap_or_default() == uri;
        if uri.is_empty() || is_default {
            return Some(local.to_owned());
        }
        prefixes.iter().find(|(_, known)| known == uri).map(|(prefix, _)| format!("{prefix}:{local}"))
    }

    /// Variables after `$`, and functions and variables elsewhere. There are none in strings, comments and text.
    fn expression(&mut self, element: Option<usize>, whole: Range<usize>, offset: usize, form: Form) {
        let text = self.source.text.as_str();
        let (start, is_variable) = start_of(text, offset);
        self.range = start..offset;
        let inner = self.source.without_markup(&whole);
        let start = self.range.start.saturating_sub(whole.start);
        if !Variables::new(&inner, form).is_code(start) {
            return;
        }
        let before = inner.get(..start).unwrap_or_default();
        let variables = Variables::new(before, form);
        for bound in variables.known(before.len()).take(50) {
            let name = format!("${}", before.get(bound).unwrap_or_default());
            self.add(&name, name.clone(), 6, "");
        }
        self.definitions(Kind::Variable, element);
        if is_variable {
            return;
        }
        self.definitions(Kind::Function, element);
        let prefixes = names::prefixes(self.source, element);
        for signature in built_in(self.source.language) {
            let local = signature.name.local_name();
            let name = match signature.name.namespace() {
                Some(FN) | None => local.to_owned(),
                Some(uri) => match prefixes.iter().find(|(_, known)| known == uri) {
                    Some((prefix, _)) => format!("{prefix}:{local}"),
                    None => continue,
                },
            };
            self.function(&name, 3, &signature.to_string(), signature.params.is_empty() && !signature.variadic);
        }
    }
}

/// Where the name at an offset begins, with the `$` of a variable, and whether it is one.
fn start_of(text: &str, offset: usize) -> (usize, bool) {
    let name = name_at(text, offset).start;
    let is_variable = text.get(..name).is_some_and(|before| before.ends_with('$'));
    (name - usize::from(is_variable), is_variable)
}

/// Which expressions the value of an attribute has, or the content of an element if there is no name. `None` if it has none.
fn form(source: &Source, element: Option<usize>, attribute: &str) -> Option<Form> {
    let Some(element) = element else { return (source.language == Language::XQuery).then_some(Form::Query) };
    let (uri, local) = source.scan.expanded(element);
    match uri.as_str() {
        _ if attribute.is_empty() => (source.language == Language::Xslt).then_some(Form::Template),
        SCH => Some(Form::Expression),
        _ => match names::known_attribute(source, element, attribute) {
            Some("use-when") => Some(Form::Expression),
            // Shadow attributes are templates for the value of the attribute without `_` (XSLT 3.0 §3.13.2).
            Some(name) if name.starts_with('_') => Some(Form::Template),
            Some(name) if uri == XSL => {
                let known = vocabulary::attributes(local).into_iter().find(|a| a.name == name)?;
                match known.kind {
                    "expression" | "pattern" => Some(Form::Expression),
                    _ => known.is_template.then_some(Form::Template),
                }
            }
            Some(_) => None,
            None => (uri != XSL).then_some(Form::Template),
        },
    }
}

/// The same for a place in the value. Outside of the braces of a shadow attribute is the text of an expression, if the
/// attribute has one.
pub(crate) fn form_at(
    source: &Source,
    element: Option<usize>,
    attribute: &str,
    (value, at): (&str, usize),
) -> Option<Form> {
    let form = form(source, element, attribute)?;
    let shadowed = attribute.rsplit(':').next().and_then(|local| local.strip_prefix('_'));
    let Some(local) = shadowed.filter(|_| form == Form::Template) else { return Some(form) };
    let prefix = attribute.rsplit_once(':').map_or(String::new(), |(prefix, _)| format!("{prefix}:"));
    let is_expression = self::form(source, element, &format!("{prefix}{local}")) == Some(Form::Expression);
    let is_text = !Variables::new(value, Form::Template).is_code(at);
    Some(if is_expression && is_text { Form::Expression } else { form })
}

/// What to show about the name at an offset.
pub(crate) fn describe(target: &Target, program: &Program) -> Option<String> {
    let mut lines: Vec<String> =
        names::find(target, program).into_iter().map(|(_, definition)| definition.detail).collect();
    if lines.is_empty() && target.kind == Kind::Function {
        let language = program.parts.first()?.language;
        let is_same = |s: &FunctionSignature| {
            format!("{{{}}}{}", s.name.namespace().unwrap_or_default(), s.name.local_name()) == target.key
        };
        lines = built_in(language).iter().filter(|s| is_same(s)).map(ToString::to_string).collect();
        lines.sort_by_key(String::len);
    }
    lines.truncate(10);
    (!lines.is_empty()).then(|| format!("```\n{}\n```", lines.join("\n")))
}
