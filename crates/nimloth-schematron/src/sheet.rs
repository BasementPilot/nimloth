//! The stylesheet for a pattern.
//!
//! It yields arrays: the number of an [`Output`], a node, and then documents
//! with what depends on the node, in the order in which [`Output`] lists it.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::{Document, DocumentBuilder, Error, Node, NodeKind, QName, Result};

use crate::SVRL_NAMESPACE;
use crate::load::{Elem, substitute};
use crate::model::{
    Assertion, Expression, Label, Let, Model, NoteModel, Part, Phase, Rich, RuleModel, RulePart, RuleSet, XSL,
};

/// The namespace of the names that schemas cannot see.
pub(crate) const OWN: &str = "urn:nimloth:schematron";
/// How deeply elements of other languages can be nested in a schema.
const MAX_FOREIGN_DEPTH: usize = 128;

/// The mode in which a stylesheet starts.
pub(crate) fn start_mode() -> QName {
    QName::new(Some(OWN), "start")
}

fn own(name: &str) -> String {
    format!("Q{{{OWN}}}{name}")
}

/// An attribute in the report.
#[derive(Debug)]
pub(crate) enum Labelled {
    Fixed(Option<String>),
    /// The value is in the array.
    Dynamic,
}

impl Labelled {
    fn of(label: &Label) -> Self {
        match label {
            Label::Fixed(text) => Self::Fixed(text.clone()),
            Label::Variable(_) => Self::Dynamic,
        }
    }
}

#[derive(Debug)]
pub(crate) struct RuleOutput {
    pub id: Option<String>,
    pub context: String,
    pub visit_each: Option<String>,
    pub role: Labelled,
    pub flag: Labelled,
}

#[derive(Debug)]
pub(crate) struct NoteOutput {
    pub id: String,
    pub role: Option<String>,
    pub scheme: Option<String>,
    pub rich: Rich,
}

#[derive(Debug)]
pub(crate) struct CheckOutput {
    pub is_report: bool,
    pub id: Option<String>,
    pub test: String,
    pub role: Labelled,
    pub flag: Labelled,
    pub severity: Labelled,
    pub rich: Rich,
    pub diagnostics: Vec<NoteOutput>,
    pub properties: Vec<NoteOutput>,
}

/// What an array stands for.
#[derive(Debug)]
pub(crate) enum Output {
    /// The pattern is applied to a document.
    Active,
    /// A rule is applied to a node: role and flag, if they are dynamic.
    Fired(Arc<RuleOutput>),
    /// An assertion failed, or a report is there: the message, then role, flag
    /// and severity, if they are dynamic, the diagnostics and the properties.
    Found(Arc<CheckOutput>),
}

/// Makes the stylesheet for a pattern in a phase.
pub(crate) fn make(model: &Model, phase: Option<&Phase>, set: &RuleSet) -> Result<(Document, Vec<Output>)> {
    let mut sheet = Sheet::new(model)?;
    sheet.stylesheet(model, phase, set)?;
    Ok((sheet.builder.finish()?, sheet.outputs))
}

/// Makes the stylesheet that yields the number of the first phase whose condition holds, and nothing
/// if there is none.
pub(crate) fn choose<'m>(model: &Model, phases: impl Iterator<Item = (usize, &'m Expression)>) -> Result<Document> {
    let mut sheet = Sheet::new(model)?;
    sheet.root(model)?;
    for declaration in &model.foreign {
        sheet.copy(declaration, &declaration.node, 0)?;
    }
    sheet.globals([&model.lets, &[], &[]])?;
    sheet.open("template", &[("match", "."), ("mode", &own("start"))], None)?;
    sheet.open("choose", &[], None)?;
    for (number, when) in phases {
        sheet.open_with("when", "test", when)?;
        sheet.empty("sequence", &[("select", &number.to_string())])?;
        sheet.close()?;
    }
    for _ in 0..3 {
        sheet.close()?;
    }
    sheet.builder.finish()
}

struct Sheet {
    builder: DocumentBuilder,
    module: Option<String>,
    base: Option<String>,
    version: &'static str,
    outputs: Vec<Output>,
    /// The number of the next variable for a part of an array.
    next: usize,
}

impl Sheet {
    fn new(model: &Model) -> Result<Self> {
        let mut builder = DocumentBuilder::new();
        let module = model.node.root().document_uri().map(str::to_owned);
        let base = model.node.base_uri();
        if let Some(uri) = &module {
            builder.set_document_uri(uri);
        }
        if let Some(uri) = &base {
            builder.set_base_uri(uri);
        }
        let version = model.binding.version();
        Ok(Self { builder, module, base, version, outputs: vec![Output::Active], next: 0 })
    }

    /// Starts the stylesheet.
    fn root(&mut self, model: &Model) -> Result<()> {
        let namespaces: Vec<(Option<&str>, &str)> =
            model.namespaces.iter().map(|(prefix, uri)| (Some(prefix.as_str()), uri.as_str())).collect();
        self.builder.start_element(QName::new(Some(XSL), "stylesheet"), &namespaces)?;
        self.builder.attribute(QName::local("version"), "3.0")?;
        self.builder.attribute(QName::local("exclude-result-prefixes"), "#all")
    }
}

impl Sheet {
    /// Starts an instruction or declaration. Errors in it are at the place of
    /// the node.
    fn open(&mut self, name: &str, attributes: &[(&str, &str)], place: Option<&Node>) -> Result<()> {
        self.builder.start_element(QName::new(Some(XSL), name), &[])?;
        if let Some(place) = place {
            self.place(place)?;
        }
        for (name, value) in attributes {
            self.builder.attribute(QName::local(name), value)?;
        }
        Ok(())
    }

    /// Says where the element comes from that was started last.
    fn place(&mut self, node: &Node) -> Result<()> {
        let element = self.builder.last_element();
        if let Some(line) = node.line() {
            self.builder.set_line(element, line);
        }
        if let Some(base) = node.base_uri().filter(|base| Some(base) != self.base.as_ref()) {
            self.builder.set_node_base_uri(element, &base);
        }
        // Something that was included.
        match node.root().document_uri().filter(|uri| Some(*uri) != self.module.as_deref()) {
            Some(uri) => self.builder.attribute(QName::new(Some(nimloth_xslt::ORIGIN), "module"), uri),
            None => Ok(()),
        }
    }

    fn close(&mut self) -> Result<()> {
        self.builder.end_element()
    }

    fn empty(&mut self, name: &str, attributes: &[(&str, &str)]) -> Result<()> {
        self.open(name, attributes, None)?;
        self.close()
    }

    /// Starts something with an expression of the schema.
    fn open_with(&mut self, name: &str, attribute: &str, expression: &Expression) -> Result<()> {
        let attributes = [("version", self.version), (attribute, expression.text.as_str())];
        self.open(name, &attributes, Some(&expression.node))
    }

    /// Declares a variable whose value is an expression of the schema.
    fn variable(&mut self, name: &str, expression: &Expression) -> Result<()> {
        self.open_with("variable", "select", expression)?;
        self.builder.attribute(QName::local("name"), name)?;
        self.close()
    }

    fn stylesheet(&mut self, model: &Model, phase: Option<&Phase>, set: &RuleSet) -> Result<()> {
        self.root(model)?;
        for declaration in model.foreign.iter().chain(&set.foreign) {
            self.copy(declaration, &declaration.node, 0)?;
        }
        let phase_lets = phase.map(|p| p.lets.as_slice()).unwrap_or_default();
        self.globals([&model.lets, phase_lets, &set.lets])?;
        self.start(phase.and_then(|p| p.from.as_ref()), set)?;
        let count = set.rules.len();
        for (index, rule) in set.rules.iter().enumerate() {
            // The first rule that matches a node counts, in a group all of them.
            let mode = Self::mode(set, index);
            self.rule(rule, &mode, &(count - index).to_string())?;
        }
        self.close()
    }

    fn mode(set: &RuleSet, rule: usize) -> String {
        own(&format!("rules{}", if set.is_group { rule } else { 0 }))
    }

    /// The variables that all rules see. Those of the pattern come before those
    /// of the phase, and these before those of the schema.
    fn globals(&mut self, levels: [&[Let]; 3]) -> Result<()> {
        let all = || levels.iter().flat_map(|lets| lets.iter());
        let names: HashSet<&str> = all().map(|l| l.name.as_str()).collect();
        if names.len() == all().count() {
            return all().try_for_each(|variable| self.declaration(variable));
        }
        // Declarations of a stylesheet cannot hide each other, variables in
        // a template can.
        let variables = own("variables");
        self.open("variable", &[("name", &variables), ("as", "map(*)")], None)?;
        all().try_for_each(|variable| self.declaration(variable))?;
        self.open("map", &[], None)?;
        let mut names: Vec<&str> = names.into_iter().collect();
        names.sort_unstable();
        for name in &names {
            self.empty("map-entry", &[("key", &format!("'{name}'")), ("select", &format!("${name}"))])?;
        }
        self.close()?;
        self.close()?;
        for name in names {
            self.empty("variable", &[("name", name), ("select", &format!("${variables}('{name}')"))])?;
        }
        Ok(())
    }

    fn declaration(&mut self, variable: &Let) -> Result<()> {
        let mut attributes = vec![("version", self.version), ("name", variable.name.as_str())];
        attributes.extend(variable.ty.as_deref().map(|ty| ("as", ty)));
        attributes.extend(variable.value.as_deref().map(|value| ("select", value)));
        self.open("variable", &attributes, Some(&variable.elem.node))?;
        if variable.value.is_none() {
            self.copy_children(&variable.elem, &variable.elem.node, 0)?;
        }
        self.close()
    }

    /// The template that applies the rules to all nodes.
    fn start(&mut self, from: Option<&Expression>, set: &RuleSet) -> Result<()> {
        self.open("template", &[("match", "."), ("mode", &own("start"))], None)?;
        if let Some(documents) = &set.documents {
            let name = own("documents");
            self.variable(&name, documents)?;
            self.open("for-each", &[("select", &format!("document(${name}, root(.))"))], Some(&documents.node))?;
        }
        self.empty("sequence", &[("select", "[0, .]")])?;
        let mut select = String::new();
        if let Some(from) = from {
            let name = own("from");
            self.variable(&name, from)?;
            select = format!("${name}/");
        }
        select.push_str("descendant-or-self::node()/(. | @*)");
        let modes = if set.is_group { set.rules.len() } else { 1 };
        for index in 0..modes {
            self.empty("apply-templates", &[("select", &select), ("mode", &Self::mode(set, index))])?;
        }
        if set.documents.is_some() {
            self.close()?;
        }
        self.close()?;
        for index in 0..modes {
            let mode = Self::mode(set, index);
            self.empty("mode", &[("name", &mode), ("on-no-match", "deep-skip")])?;
            // All nodes are selected: the built-in rule would go to the
            // children of the document again.
            self.empty("template", &[("match", "/"), ("mode", &mode), ("priority", "0")])?;
        }
        Ok(())
    }

    fn rule(&mut self, rule: &RuleModel, mode: &str, priority: &str) -> Result<()> {
        self.open_with("template", "match", &rule.context)?;
        self.builder.attribute(QName::local("mode"), mode)?;
        self.builder.attribute(QName::local("priority"), priority)?;
        // What is visited can be values, and reports are about nodes.
        self.empty("variable", &[("name", &own("node")), ("select", ".")])?;
        if let Some(each) = &rule.visit_each {
            self.open_with("for-each", "select", each)?;
        }
        // Its role and flag can depend on its variables.
        let first = rule.parts.iter().position(|p| matches!(p, RulePart::Assertion(_))).unwrap_or(rule.parts.len());
        for (index, part) in rule.parts.iter().enumerate() {
            if index == first {
                self.fired(rule)?;
            }
            match part {
                RulePart::Let(variable) => self.declaration(variable)?,
                RulePart::Assertion(assertion) => self.assertion(assertion, rule)?,
            }
        }
        if first == rule.parts.len() {
            self.fired(rule)?;
        }
        if rule.visit_each.is_some() {
            self.close()?;
        }
        self.close()
    }

    fn fired(&mut self, rule: &RuleModel) -> Result<()> {
        let mut parts = Vec::new();
        self.label(&rule.role, &mut parts)?;
        self.label(&rule.flag, &mut parts)?;
        let output = RuleOutput {
            id: rule.id.clone(),
            context: rule.context.text.clone(),
            visit_each: rule.visit_each.as_ref().map(|e| e.text.clone()),
            role: Labelled::of(&rule.role),
            flag: Labelled::of(&rule.flag),
        };
        self.yields(Output::Fired(Arc::new(output)), "", &parts)
    }

    fn assertion(&mut self, assertion: &Assertion, rule: &RuleModel) -> Result<()> {
        if assertion.is_report {
            self.open_with("if", "test", &assertion.test)?;
        } else {
            self.open("choose", &[], Some(&assertion.test.node))?;
            self.open_with("when", "test", &assertion.test)?;
            self.close()?;
            self.open("otherwise", &[], None)?;
        }
        let mut parts = Vec::new();
        self.message(&assertion.message, None, &mut parts)?;
        self.label(&assertion.role, &mut parts)?;
        self.label(&assertion.flag, &mut parts)?;
        self.label(&assertion.severity, &mut parts)?;
        for note in assertion.diagnostics.iter().chain(&assertion.properties) {
            self.message(&note.message, Some(&note.node), &mut parts)?;
        }
        let mut subject_first = String::new();
        if let Some(subject) = assertion.subject.as_ref().or(rule.subject.as_ref()) {
            let name = own("subject");
            self.variable(&name, subject)?;
            subject_first = format!("${name}, ");
        }
        let notes = |notes: &[Rc<NoteModel>]| -> Vec<NoteOutput> {
            let note = |n: &Rc<NoteModel>| NoteOutput {
                id: n.id.clone(),
                role: n.role.clone(),
                scheme: n.scheme.clone(),
                rich: n.rich.clone(),
            };
            notes.iter().map(note).collect()
        };
        let output = CheckOutput {
            is_report: assertion.is_report,
            id: assertion.id.clone(),
            test: assertion.test.text.clone(),
            role: Labelled::of(&assertion.role),
            flag: Labelled::of(&assertion.flag),
            severity: Labelled::of(&assertion.severity),
            rich: assertion.rich.clone(),
            diagnostics: notes(&assertion.diagnostics),
            properties: notes(&assertion.properties),
        };
        self.yields(Output::Found(Arc::new(output)), &subject_first, &parts)?;
        self.close()?;
        if !assertion.is_report {
            self.close()?;
        }
        Ok(())
    }

    /// Yields an array with a node and the variables in `parts`. The node is the
    /// one that is visited, or the context, unless `before` has one.
    fn yields(&mut self, output: Output, before: &str, parts: &[String]) -> Result<()> {
        let nodes = format!("({before}., ${})[. instance of node()][1]", own("node"));
        let mut select = format!("[{}, {nodes}", self.outputs.len());
        for part in parts {
            select.push_str(", $");
            select.push_str(part);
        }
        select.push(']');
        self.outputs.push(output);
        self.empty("sequence", &[("select", &select)])
    }

    fn open_part(&mut self, place: Option<&Node>, parts: &mut Vec<String>) -> Result<()> {
        let name = own(&format!("part{}", self.next));
        self.next += 1;
        self.open("variable", &[("name", &name)], place)?;
        parts.push(name);
        // A variable without any content would be a string and not a tree.
        self.empty("sequence", &[("select", "()")])
    }

    fn label(&mut self, label: &Label, parts: &mut Vec<String>) -> Result<()> {
        let Label::Variable(variable) = label else { return Ok(()) };
        self.open_part(None, parts)?;
        self.open("value-of", &[("select", &variable.text), ("separator", " ")], Some(&variable.node))?;
        self.close()?;
        self.close()
    }

    fn message(&mut self, message: &[Part], place: Option<&Node>, parts: &mut Vec<String>) -> Result<()> {
        self.open_part(place, parts)?;
        self.content(message)?;
        self.close()
    }

    /// The content of a message; the model limits how deep it is.
    fn content(&mut self, message: &[Part]) -> Result<()> {
        for part in message {
            match part {
                Part::Text(text) => {
                    self.open("text", &[], None)?;
                    self.builder.text(text);
                    self.close()?;
                }
                Part::ValueOf(expression) => {
                    self.open_with("value-of", "select", expression)?;
                    self.close()?;
                }
                Part::Name(None) => self.empty("value-of", &[("select", "name()")])?,
                Part::Name(Some(path)) => {
                    self.open_with("value-of", "select", path)?;
                    self.close()?;
                }
                Part::Inline(name, attribute, content) => {
                    let name = QName::with_prefix(Some("svrl"), Some(SVRL_NAMESPACE), name);
                    self.builder.start_element(name, &[(Some("svrl"), SVRL_NAMESPACE)])?;
                    if let Some((name, value)) = attribute {
                        // Attributes of literal elements are templates.
                        let value = value.replace('{', "{{").replace('}', "}}");
                        self.builder.attribute(QName::local(name), &value)?;
                    }
                    self.content(content)?;
                    self.close()?;
                }
                Part::Foreign(elem) => self.copy(elem, &elem.node, 0)?,
            }
        }
        Ok(())
    }

    /// Copies an element of another language. Instructions of XSLT in it are
    /// executed.
    fn copy(&mut self, elem: &Elem, node: &Node, depth: usize) -> Result<()> {
        let Some(name) = node.name() else { return Ok(()) };
        if depth > MAX_FOREIGN_DEPTH {
            return Err(Error::limit(format!(
                "more than {MAX_FOREIGN_DEPTH} elements of other languages in each other"
            )));
        }
        // The prefixes in the schema document count here, and those of `ns`.
        let scope = if depth == 0 { node.in_scope_namespaces() } else { Vec::new() };
        let mut namespaces: Vec<(Option<&str>, &str)> = match depth {
            0 => scope.iter().map(|(prefix, uri)| (prefix.as_deref(), uri.as_str())).collect(),
            _ => node.namespace_declarations(),
        };
        namespaces.retain(|(prefix, uri)| !uri.is_empty() && prefix.is_some_and(|p| p != "xml"));
        self.builder.start_element(name.clone(), &namespaces)?;
        let is_xslt = name.namespace() == Some(XSL);
        if is_xslt {
            self.place(node)?;
        }
        if depth == 0 && is_xslt && node.attribute(None, "version").is_none() {
            self.builder.attribute(QName::local("version"), self.version)?;
        }
        for attribute in node.attributes() {
            if let Some(name) = attribute.name() {
                let value = substitute(&attribute.string_value(), &elem.parameters);
                self.builder.attribute(name.clone(), &value)?;
            }
        }
        self.copy_children(elem, node, depth + 1)?;
        self.close()
    }

    fn copy_children(&mut self, elem: &Elem, node: &Node, depth: usize) -> Result<()> {
        for child in node.children() {
            match child.kind() {
                NodeKind::Element => self.copy(elem, &child, depth)?,
                NodeKind::Text => self.builder.text(&child.string_value()),
                _ => {}
            }
        }
        Ok(())
    }
}
