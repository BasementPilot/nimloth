//! What a schema says, with abstract patterns and rules in place.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::{Error, Node, NodeKind, Result, chars, namespaces};

use crate::load::{Elem, Loader, invalid, place};

pub(crate) const XSL: &str = "http://www.w3.org/1999/XSL/Transform";
/// How deeply elements in messages can be nested.
pub(crate) const MAX_INLINE_DEPTH: usize = 64;

/// The language of the expressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Binding {
    Xslt1,
    Xslt2,
    Xslt3,
}

impl Binding {
    fn new(name: Option<&str>) -> Result<Self> {
        Ok(match name.map(|n| n.trim_matches(is_xml_whitespace).to_ascii_lowercase()).as_deref() {
            None | Some("xslt" | "xslt1" | "xpath" | "xpath1") => Self::Xslt1,
            Some("xslt2" | "xpath2") => Self::Xslt2,
            Some("xslt3" | "xpath3" | "xpath31") => Self::Xslt3,
            Some(other) => return Err(Error::unsupported(format!("the query binding '{other}'"))),
        })
    }

    /// The attribute `version` of XSLT that stands for it.
    pub fn version(self) -> &'static str {
        match self {
            Self::Xslt1 => "1.0",
            Self::Xslt2 => "2.0",
            Self::Xslt3 => "3.0",
        }
    }
}

/// An expression or pattern, and the element that has it.
#[derive(Clone)]
pub(crate) struct Expression {
    pub text: String,
    pub node: Node,
}

pub(crate) struct Let {
    pub name: String,
    pub ty: Option<String>,
    /// Without it, the content is the value.
    pub value: Option<String>,
    pub elem: Elem,
}

/// An attribute whose value can be that of a variable.
#[derive(Clone)]
pub(crate) enum Label {
    Fixed(Option<String>),
    Variable(Expression),
}

impl Label {
    fn of(elem: &Elem, name: &str) -> Self {
        match elem.expression(name) {
            Some(text) if text.trim_matches(is_xml_whitespace).strip_prefix('$').is_some_and(chars::is_qname) => {
                Self::Variable(Expression {
                    text: text.trim_matches(is_xml_whitespace).to_owned(),
                    node: elem.node.clone(),
                })
            }
            other => Self::Fixed(other),
        }
    }
}

/// A part of a message.
pub(crate) enum Part {
    Text(String),
    ValueOf(Expression),
    Name(Option<Expression>),
    /// `emph`, `dir` and `span` with their attribute.
    Inline(&'static str, Option<(&'static str, String)>, Vec<Part>),
    /// An element of another namespace, and the parts for elements of Schematron in it.
    Foreign(Elem, Inside),
}

/// Parts of messages by the identity of their elements.
pub(crate) type Inside = HashMap<(u64, u32, u32), Part>;

/// What elements with messages say about them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Rich {
    pub see: Option<String>,
    pub icon: Option<String>,
    pub fpi: Option<String>,
    pub language: Option<String>,
    pub space: Option<String>,
}

impl Rich {
    fn of(elem: &Elem) -> Self {
        let xml = |name: &str| elem.node.attribute(Some(namespaces::XML), name).map(|a| a.string_value());
        Self {
            see: elem.attribute("see"),
            icon: elem.attribute("icon"),
            fpi: elem.attribute("fpi"),
            language: xml("lang"),
            space: xml("space"),
        }
    }
}

pub(crate) struct Assertion {
    pub is_report: bool,
    pub test: Expression,
    pub id: Option<String>,
    pub role: Label,
    pub flag: Label,
    pub severity: Label,
    pub subject: Option<Expression>,
    pub diagnostics: Vec<Rc<NoteModel>>,
    pub properties: Vec<Rc<NoteModel>>,
    pub rich: Rich,
    pub message: Vec<Part>,
}

/// A diagnostic or property.
pub(crate) struct NoteModel {
    pub id: String,
    pub role: Option<String>,
    pub scheme: Option<String>,
    pub rich: Rich,
    pub message: Vec<Part>,
    pub node: Node,
}

pub(crate) enum RulePart {
    Let(Let),
    Assertion(Box<Assertion>),
}

pub(crate) struct RuleModel {
    pub id: Option<String>,
    pub context: Expression,
    pub visit_each: Option<Expression>,
    pub role: Label,
    pub flag: Label,
    pub subject: Option<Expression>,
    pub parts: Vec<RulePart>,
}

/// A pattern or group.
pub(crate) struct RuleSet {
    pub is_group: bool,
    pub id: Option<String>,
    pub title: Option<String>,
    pub role: Option<String>,
    pub documents: Option<Expression>,
    pub lets: Vec<Let>,
    /// Declarations of XSLT.
    pub foreign: Vec<Elem>,
    pub rules: Vec<RuleModel>,
}

pub(crate) struct Phase {
    pub id: String,
    pub from: Option<Expression>,
    /// The condition for choosing it.
    pub when: Option<Expression>,
    pub lets: Vec<Let>,
    pub active: Vec<(String, Node)>,
}

pub(crate) struct Model {
    pub binding: Binding,
    pub title: Option<String>,
    pub version: Option<String>,
    pub edition: Option<String>,
    pub default_phase: Option<String>,
    pub namespaces: Vec<(String, String)>,
    pub paragraphs: Vec<String>,
    pub lets: Vec<Let>,
    pub foreign: Vec<Elem>,
    pub phases: Vec<Phase>,
    pub sets: Vec<RuleSet>,
    pub warnings: Vec<String>,
    pub node: Node,
}

/// The content of a schema that others refer to.
#[derive(Default)]
struct Shared {
    diagnostics: HashMap<String, Rc<NoteModel>>,
    properties: HashMap<String, Rc<NoteModel>>,
    /// Abstract rules in `rules`.
    rules: HashMap<String, Elem>,
    /// Abstract patterns and groups.
    abstracts: HashMap<String, Elem>,
}

struct Reader {
    loader: Loader,
    shared: Shared,
    /// The prefixes of the schema.
    namespaces: Vec<(String, String)>,
    warnings: Vec<String>,
}

fn title_of(elem: &Elem) -> String {
    chars::collapse_whitespace(&elem.node.string_value())
}

fn is_abstract(elem: &Elem) -> bool {
    elem.attribute("abstract").is_some_and(|a| matches!(a.trim_matches(is_xml_whitespace), "true" | "1"))
}

/// Adds something with an ID that nothing else has.
fn insert<T>(into: &mut HashMap<String, T>, id: String, value: T, elem: &Elem) -> Result<()> {
    match into.insert(id, value) {
        None => Ok(()),
        Some(_) => Err(elem.invalid(format!("the id of <{}> is used twice", elem.shown()))),
    }
}

/// The attributes of the elements of Schematron, besides `see`, `icon` and `fpi`.
fn known_attributes(element: &str) -> &'static [&'static str] {
    match element {
        "schema" => &["id", "schemaVersion", "schematronEdition", "defaultPhase", "queryBinding"],
        "phase" => &["id", "from", "when"],
        "active" => &["pattern"],
        "pattern" | "group" => &["id", "abstract", "is-a", "documents", "role"],
        "rule" => &["id", "abstract", "context", "flag", "role", "subject", "visit-each"],
        "assert" | "report" => &["id", "test", "flag", "role", "subject", "severity", "diagnostics", "properties"],
        "extends" => &["rule", "href"],
        "let" => &["name", "as", "value"],
        "param" => &["name", "value"],
        "ns" => &["prefix", "uri"],
        "diagnostic" => &["id", "role"],
        "property" => &["id", "role", "scheme"],
        "name" => &["path"],
        "value-of" => &["select"],
        "p" => &["id", "class"],
        "dir" => &["value"],
        "span" => &["class"],
        _ => &["id"],
    }
}

impl Model {
    pub fn read(root: &Node, loader: Loader) -> Result<Model> {
        let element = match root.kind() {
            NodeKind::Document => root.children().find(|n| n.kind() == NodeKind::Element),
            NodeKind::Element => Some(root.clone()),
            _ => None,
        };
        let schema = Elem::new(element.ok_or_else(|| invalid(root, "there is no schema"))?);
        if schema.node.name().and_then(|n| n.namespace()) == Some("http://www.ascc.net/xml/schematron") {
            return Err(Error::unsupported("schemas for Schematron 1.5, before ISO"));
        }
        match schema.name() {
            Some("schema") => {}
            Some("library") => return Err(schema.invalid("a <library> is for other schemas, not for documents")),
            _ => return Err(schema.invalid(format!("<{}> is not a schema of ISO Schematron", schema.shown()))),
        }
        let mut reader = Reader { loader, shared: Shared::default(), namespaces: Vec::new(), warnings: Vec::new() };
        reader.check_attributes(&schema);
        reader.schema(&schema)
    }
}

impl Reader {
    /// A mistake in the name of an attribute would otherwise stay unnoticed.
    fn check_attributes(&mut self, elem: &Elem) {
        let Some(name) = elem.name() else { return };
        for attribute in elem.node.attributes() {
            let Some(attribute) = attribute.name().filter(|n| n.namespace().is_none()) else { continue };
            let local = attribute.local_name();
            if !known_attributes(name).contains(&local) && !matches!(local, "see" | "icon" | "fpi") {
                let line = elem.node.line().map(|line| format!(" (line {line})")).unwrap_or_default();
                self.warnings.push(format!("the attribute '{local}' of <{name}> has no effect{line}"));
            }
        }
    }

    fn children(&mut self, elem: &Elem) -> Result<Vec<Elem>> {
        let children = self.loader.children(elem)?;
        for child in &children {
            self.check_attributes(child);
        }
        Ok(children)
    }

    fn misplaced(elem: &Elem, parent: &Elem) -> Error {
        elem.invalid(format!("<{}> cannot be in <{}>", elem.shown(), parent.shown()))
    }

    fn schema(&mut self, schema: &Elem) -> Result<Model> {
        let mut model = Model {
            binding: Binding::new(schema.attribute("queryBinding").as_deref())?,
            title: None,
            version: schema.attribute("schemaVersion"),
            edition: schema.attribute("schematronEdition"),
            default_phase: schema.attribute("defaultPhase"),
            namespaces: Vec::new(),
            paragraphs: Vec::new(),
            lets: Vec::new(),
            foreign: Vec::new(),
            phases: Vec::new(),
            sets: Vec::new(),
            warnings: Vec::new(),
            node: schema.node.clone(),
        };
        // What is referred to can come after the reference.
        let mut sets = Vec::new();
        let mut phases = Vec::new();
        for child in self.children(schema)? {
            match child.name() {
                Some("title") => model.title = model.title.or_else(|| Some(title_of(&child))),
                Some("p") => model.paragraphs.push(child.node.string_value()),
                Some("ns") => Self::namespace(&child, &mut model.namespaces)?,
                Some("let") => model.lets.push(Self::variable(&child)?),
                Some("phase") => phases.push(child),
                Some("pattern" | "group") if is_abstract(&child) => {
                    if child.attribute("is-a").is_some() {
                        return Err(child.invalid("an abstract pattern cannot have 'is-a'"));
                    }
                    insert(&mut self.shared.abstracts, child.required("id")?, child.clone(), &child)?;
                }
                Some("pattern" | "group") => sets.push(child),
                Some("rules") => self.abstract_rules(&child)?,
                Some("diagnostics") => self.notes(&child, "diagnostic")?,
                Some("properties") => self.notes(&child, "property")?,
                Some("param") => return Err(Error::unsupported("<param> outside of patterns")),
                Some(_) => return Err(Self::misplaced(&child, schema)),
                None => Self::foreign(child, &mut model.foreign)?,
            }
        }
        self.namespaces.clone_from(&model.namespaces);
        self.check_variables(&model.lets)?;
        self.phases(&phases, &sets, &mut model)?;
        for set in &sets {
            let set = self.rule_set(set)?;
            model.sets.push(set);
        }
        model.warnings = std::mem::take(&mut self.warnings);
        Ok(model)
    }

    /// The rules in `rules`, for all patterns.
    fn abstract_rules(&mut self, elem: &Elem) -> Result<()> {
        for rule in self.children(elem)? {
            match rule.name() {
                Some("rule") if is_abstract(&rule) => {
                    insert(&mut self.shared.rules, rule.required("id")?, rule.clone(), &rule)?;
                }
                Some("rule") => return Err(rule.invalid("the rules in <rules> are abstract")),
                Some("title" | "p") | None => {}
                Some(_) => return Err(Self::misplaced(&rule, elem)),
            }
        }
        Ok(())
    }

    fn phases(&mut self, phases: &[Elem], sets: &[Elem], model: &mut Model) -> Result<()> {
        let mut ids = HashSet::new();
        for set in sets {
            if let Some(id) = set.attribute("id") {
                if self.shared.abstracts.contains_key(&id) || !ids.insert(id) {
                    return Err(set.invalid(format!("the id of <{}> is used twice", set.shown())));
                }
            }
        }
        for elem in phases {
            let phase = self.phase(elem)?;
            if let Some((unknown, node)) = phase.active.iter().find(|(id, _)| !ids.contains(id)) {
                return Err(invalid(node, format!("there is no pattern '{unknown}'")));
            }
            if model.phases.iter().any(|known| known.id == phase.id) {
                return Err(elem.invalid(format!("there are two phases '{}'", phase.id)));
            }
            model.phases.push(phase);
        }
        Ok(())
    }

    fn namespace(elem: &Elem, into: &mut Vec<(String, String)>) -> Result<()> {
        let prefix = elem.required("prefix")?.trim_matches(is_xml_whitespace).to_owned();
        let uri = elem.required("uri")?.trim_matches(is_xml_whitespace).to_owned();
        let is_xml = prefix == "xml";
        if !chars::is_ncname(&prefix) || prefix == "xmlns" || uri.is_empty() || is_xml != (uri == namespaces::XML) {
            return Err(elem.invalid(format!("'{prefix}' cannot be a prefix for '{uri}'")));
        }
        match into.iter().find(|(known, _)| *known == prefix) {
            Some((_, known)) if *known != uri => {
                return Err(elem.invalid(format!("the prefix '{prefix}' has two namespaces")));
            }
            Some(_) => {}
            None if is_xml => {}
            None => into.push((prefix, uri)),
        }
        Ok(())
    }

    /// Keeps declarations of XSLT. What else there is in other namespaces is
    /// for people and other programs.
    fn foreign(elem: Elem, into: &mut Vec<Elem>) -> Result<()> {
        let Some(name) = elem.node.name().filter(|n| n.namespace() == Some(XSL)) else { return Ok(()) };
        match name.local_name() {
            "accumulator" | "character-map" | "decimal-format" | "function" | "import" | "import-schema"
            | "include" | "key" | "param" | "template" | "use-package" | "variable" => {
                into.push(elem);
                Ok(())
            }
            other => {
                Err(Error::unsupported(format!("xsl:{other} as a part of a schema")).with_origin(&place(&elem.node)))
            }
        }
    }

    fn variable(elem: &Elem) -> Result<Let> {
        let name = elem.required("name")?.trim_matches(is_xml_whitespace).to_owned();
        if !chars::is_qname(&name) {
            return Err(elem.invalid(format!("'{name}' is not a name for a variable")));
        }
        let value = elem.expression("value");
        let mut content = elem.node.children();
        if value.is_none() && !content.any(|n| n.kind() == NodeKind::Element) {
            return Err(elem.invalid(format!("the variable '{name}' has no value")));
        }
        Ok(Let { name, ty: elem.attribute("as"), value, elem: elem.clone() })
    }

    /// The namespace and the local name: several prefixes can stand for one namespace.
    fn expanded<'n>(&self, name: &'n str) -> (Option<String>, &'n str) {
        let expanded = name.split_once(':').and_then(|(prefix, local)| {
            let (_, uri) = self.namespaces.iter().find(|(known, _)| known == prefix)?;
            Some((Some(uri.clone()), local))
        });
        expanded.unwrap_or((None, name))
    }

    /// Names must be unique among those that are declared next to each other.
    fn check_variables(&self, lets: &[Let]) -> Result<()> {
        let mut names = HashSet::new();
        match lets.iter().find(|l| !names.insert(self.expanded(&l.name))) {
            Some(twice) => Err(twice.elem.invalid(format!("the variable '{}' is declared twice", twice.name))),
            None => Ok(()),
        }
    }

    fn phase(&mut self, elem: &Elem) -> Result<Phase> {
        let expression = |name| elem.expression(name).map(|text| Expression { text, node: elem.node.clone() });
        let (from, when) = (expression("from"), expression("when"));
        let mut phase = Phase { id: elem.required("id")?, from, when, lets: Vec::new(), active: Vec::new() };
        for child in self.children(elem)? {
            match child.name() {
                Some("active") => phase
                    .active
                    .push((child.required("pattern")?.trim_matches(is_xml_whitespace).to_owned(), child.node)),
                Some("let") => phase.lets.push(Self::variable(&child)?),
                Some("p" | "title") | None => {}
                Some(_) => return Err(Self::misplaced(&child, elem)),
            }
        }
        self.check_variables(&phase.lets)?;
        Ok(phase)
    }

    fn notes(&mut self, elem: &Elem, kind: &str) -> Result<()> {
        for child in self.children(elem)? {
            match child.name() {
                Some(name) if name == kind => {
                    let id = child.required("id")?;
                    let note = Rc::new(NoteModel {
                        id: id.clone(),
                        role: child.attribute("role"),
                        scheme: child.attribute("scheme"),
                        rich: Rich::of(&child),
                        message: self.message(&child, 0)?,
                        node: child.node.clone(),
                    });
                    let into = match kind {
                        "diagnostic" => &mut self.shared.diagnostics,
                        _ => &mut self.shared.properties,
                    };
                    insert(into, id, note, &child)?;
                }
                Some(_) => return Err(Self::misplaced(&child, elem)),
                None => {}
            }
        }
        Ok(())
    }

    fn message(&mut self, elem: &Elem, depth: usize) -> Result<Vec<Part>> {
        if depth > MAX_INLINE_DEPTH {
            return Err(Error::limit_of(
                nimloth_xdm::LimitKind::Depth,
                format!("a message has more than {MAX_INLINE_DEPTH} elements in each other"),
            ));
        }
        let mut parts = Vec::new();
        for node in elem.node.children() {
            match node.kind() {
                NodeKind::Text => parts.push(Part::Text(node.string_value())),
                NodeKind::Element => parts.push(self.message_element(elem.at(node), elem, depth)?),
                _ => {}
            }
        }
        Ok(parts)
    }

    fn message_element(&mut self, child: Elem, parent: &Elem, depth: usize) -> Result<Part> {
        self.check_attributes(&child);
        let place = |text| Expression { text, node: child.node.clone() };
        let attribute = |name: &'static str| Some((name, child.attribute(name)?));
        Ok(match child.name() {
            Some("value-of") => {
                child.required("select")?;
                Part::ValueOf(place(child.expression("select").unwrap_or_default()))
            }
            Some("name") => Part::Name(child.expression("path").map(place)),
            Some("emph") => Part::Inline("emph", None, self.message(&child, depth + 1)?),
            Some("span") => Part::Inline("span", attribute("class"), self.message(&child, depth + 1)?),
            // SVRL has another name for the attribute.
            Some("dir") => {
                let direction = child.attribute("value").map(|value| ("dir", value));
                Part::Inline("dir", direction, self.message(&child, depth + 1)?)
            }
            Some(_) => return Err(Self::misplaced(&child, parent)),
            None => {
                let inside = self.inside(&child, depth)?;
                Part::Foreign(child, inside)
            }
        })
    }

    /// The elements of Schematron in one of another namespace: they mean there what they mean elsewhere in a message.
    fn inside(&mut self, elem: &Elem, depth: usize) -> Result<Inside> {
        let mut found = Inside::new();
        let mut waiting = vec![(elem.clone(), depth + 1)];
        while let Some((parent, depth)) = waiting.pop() {
            for node in parent.node.children().filter(|n| n.kind() == NodeKind::Element) {
                let child = parent.at(node);
                match child.name() {
                    None => waiting.push((child, depth + 1)),
                    Some(_) => {
                        let place = child.node.identity();
                        found.insert(place, self.message_element(child, &parent, depth)?);
                    }
                }
            }
        }
        Ok(found)
    }

    /// The last value counts if a parameter is there twice, as in published
    /// rules (EN 16931) and in what their authors make of them.
    fn parameters(&mut self, children: &[Elem]) -> Result<Vec<(String, Option<String>)>> {
        let mut out: Vec<(String, Option<String>)> = Vec::new();
        for child in children.iter().filter(|c| c.name() == Some("param")) {
            let name = child.required("name")?.trim_matches(is_xml_whitespace).to_owned();
            let value = child.attribute("value");
            match out.iter_mut().find(|(known, _)| *known == name) {
                Some(known) => {
                    let line = child.node.line().map(|line| format!(" (line {line})")).unwrap_or_default();
                    self.warnings.push(format!("the parameter '{name}' is there twice, the last value counts{line}"));
                    known.1 = value;
                }
                None => out.push((name, value)),
            }
        }
        Ok(out)
    }

    fn rule_set(&mut self, elem: &Elem) -> Result<RuleSet> {
        let Some(is_a) = elem.attribute("is-a") else { return self.rules_of(elem, elem) };
        let is_a = is_a.trim_matches(is_xml_whitespace);
        let template = self.shared.abstracts.get(is_a).filter(|t| t.name() == elem.name()).cloned();
        let template = template.ok_or_else(|| elem.invalid(format!("there is no abstract pattern '{is_a}'")))?;
        let own = self.children(elem)?;
        if let Some(wrong) = own.iter().find(|c| !matches!(c.name(), Some("param" | "title" | "p") | None)) {
            return Err(wrong.invalid(format!("<{}> cannot be in a pattern with 'is-a'", wrong.shown())));
        }
        let mut values = self.parameters(&own)?;
        let declared = self.children(&template)?;
        for (name, default) in self.parameters(&declared)? {
            if !values.iter().any(|(known, _)| *known == name) {
                values.push((name, default));
            }
        }
        let mut parameters = Vec::new();
        for (name, value) in values {
            match value {
                Some(value) => parameters.push((name, value)),
                None => return Err(elem.invalid(format!("the parameter '{name}' has no value"))),
            }
        }
        let template = template.with_parameters(parameters);
        let set = self.rules_of(&template, elem);
        // Then what was made of the parameters is not complete.
        template.parameters.check()?;
        let mut set = set?;
        if let Some(title) = own.iter().find(|c| c.name() == Some("title")) {
            set.title = Some(title_of(title));
        }
        Ok(set)
    }

    /// The pattern `elem` with the rules of `source`, which is the same or an
    /// abstract pattern.
    fn rules_of(&mut self, source: &Elem, elem: &Elem) -> Result<RuleSet> {
        let documents = |from: &Elem| {
            let text = from.expression("documents")?;
            Some(Expression { text, node: from.node.clone() })
        };
        let mut set = RuleSet {
            is_group: elem.name() == Some("group"),
            id: elem.attribute("id"),
            title: None,
            role: elem.attribute("role").or_else(|| source.attribute("role")),
            documents: documents(elem).or_else(|| documents(source)),
            lets: Vec::new(),
            foreign: Vec::new(),
            rules: Vec::new(),
        };
        let children = self.children(source)?;
        let mut local = HashMap::new();
        for child in children.iter().filter(|c| c.name() == Some("rule") && is_abstract(c)) {
            insert(&mut local, child.required("id")?, child.clone(), child)?;
        }
        for child in children {
            match child.name() {
                Some("title") => set.title = Some(title_of(&child)),
                Some("p") => {}
                Some("param") if is_abstract(source) => {}
                Some("let") => set.lets.push(Self::variable(&child)?),
                Some("rule") if is_abstract(&child) => {}
                Some("rule") => {
                    let rule = self.rule(&child, &local)?;
                    set.rules.push(rule);
                }
                Some(_) => return Err(Self::misplaced(&child, source)),
                None => Self::foreign(child, &mut set.foreign)?,
            }
        }
        self.check_variables(&set.lets)?;
        Ok(set)
    }

    fn rule(&mut self, elem: &Elem, local: &HashMap<String, Elem>) -> Result<RuleModel> {
        elem.required("context")?;
        let expression = |name: &str| elem.expression(name).map(|text| Expression { text, node: elem.node.clone() });
        let mut parts = Vec::new();
        self.rule_parts(elem, local, &mut parts)?;
        Ok(RuleModel {
            id: elem.attribute("id"),
            context: Expression { text: elem.expression("context").unwrap_or_default(), node: elem.node.clone() },
            visit_each: expression("visit-each"),
            role: Label::of(elem, "role"),
            flag: Label::of(elem, "flag"),
            subject: expression("subject"),
            parts,
        })
    }

    /// The variables and assertions of a rule and of those that it extends. The
    /// loader limits how deep that goes.
    fn rule_parts(&mut self, elem: &Elem, local: &HashMap<String, Elem>, parts: &mut Vec<RulePart>) -> Result<()> {
        let mut names = HashSet::new();
        for child in self.children(elem)? {
            match child.name() {
                Some("let") => {
                    let variable = Self::variable(&child)?;
                    let (namespace, local) = self.expanded(&variable.name);
                    if !names.insert((namespace, local.to_owned())) {
                        return Err(child.invalid(format!("the variable '{}' is declared twice", variable.name)));
                    }
                    parts.push(RulePart::Let(variable));
                }
                Some(kind @ ("assert" | "report")) => {
                    let assertion = self.assertion(&child, kind == "report")?;
                    parts.push(RulePart::Assertion(Box::new(assertion)));
                }
                Some("extends") => {
                    let id = child.required("rule")?;
                    let id = id.trim_matches(is_xml_whitespace);
                    let found = local.get(id).or_else(|| self.shared.rules.get(id)).map(|rule| rule.node.clone());
                    let found = found.ok_or_else(|| child.invalid(format!("there is no abstract rule '{id}' here")))?;
                    let rule = child.follow(format!("the rule '{id}'"), found)?;
                    self.rule_parts(&rule, local, parts)?;
                }
                Some("title" | "p") => {}
                Some(_) => return Err(Self::misplaced(&child, elem)),
                None if child.node.name().is_some_and(|n| n.namespace() == Some(XSL)) => {
                    return Err(Error::unsupported("elements of XSLT in rules").with_origin(&place(&child.node)));
                }
                None => {}
            }
        }
        Ok(())
    }

    fn assertion(&mut self, elem: &Elem, is_report: bool) -> Result<Assertion> {
        elem.required("test")?;
        let references = |name: &str, known: &HashMap<String, Rc<NoteModel>>| -> Result<Vec<Rc<NoteModel>>> {
            let find = |id: &str| {
                let found = known.get(id).cloned();
                found.ok_or_else(|| elem.invalid(format!("'{id}' is not in <{name}>")))
            };
            elem.attribute(name).unwrap_or_default().split_whitespace().map(find).collect()
        };
        let expression = |text| Expression { text, node: elem.node.clone() };
        Ok(Assertion {
            is_report,
            test: expression(elem.expression("test").unwrap_or_default()),
            id: elem.attribute("id"),
            role: Label::of(elem, "role"),
            flag: Label::of(elem, "flag"),
            severity: Label::of(elem, "severity"),
            subject: elem.expression("subject").map(expression),
            diagnostics: references("diagnostics", &self.shared.diagnostics)?,
            properties: references("properties", &self.shared.properties)?,
            rich: Rich::of(elem),
            message: self.message(elem, 0)?,
        })
    }
}
