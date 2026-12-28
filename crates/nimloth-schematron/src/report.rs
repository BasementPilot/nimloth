//! What a validation found, and the report in SVRL.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use nimloth_xdm::node::construct::{Tree, XSLT};
use nimloth_xdm::{Document, Error, Item, Node, NodeKind, QName, Result, Sequence, WorkBudget, chars, namespaces};
use nimloth_xslt::{PATTERN_ERROR, Profile};

use crate::SVRL_NAMESPACE;
use crate::model::Rich;
use crate::sheet::{CheckOutput, Labelled, NoteOutput, OWN, Output, RuleOutput};

/// What the report says about the schema.
#[derive(Debug)]
pub(crate) struct Header {
    pub title: Option<String>,
    pub version: Option<String>,
    pub edition: Option<String>,
    pub phase: String,
    pub namespaces: Vec<(String, String)>,
    pub paragraphs: Vec<String>,
}

/// What it says about a pattern.
#[derive(Debug)]
pub(crate) struct PatternInfo {
    pub is_group: bool,
    pub id: Option<String>,
    pub title: Option<String>,
    pub role: Option<String>,
    /// Whether the pattern is for other documents than the one to validate.
    pub has_documents: bool,
}

/// A rule that was applied to a node.
#[derive(Clone, Debug)]
pub struct Rule {
    data: Arc<RuleOutput>,
    role: Option<String>,
    flags: Vec<String>,
    document: Option<String>,
}

impl Rule {
    /// The `id` of the rule.
    pub fn id(&self) -> Option<&str> {
        self.data.id.as_deref()
    }

    /// Its `context`.
    pub fn context(&self) -> &str {
        &self.data.context
    }

    /// Its `role`.
    pub fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }

    /// The names in its `flag`.
    pub fn flags(&self) -> &[String] {
        &self.flags
    }
}

/// Which element of the schema a [`Finding`] comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindingKind {
    /// The test of an `assert` is not true.
    FailedAssert,
    /// The test of a `report` is true.
    SuccessfulReport,
}

/// A diagnostic or property of a [`Finding`].
#[derive(Clone, Debug)]
pub struct Note {
    data: Arc<CheckOutput>,
    /// Its place among the diagnostics, or the properties.
    index: usize,
    is_property: bool,
    content: Node,
}

impl Note {
    fn data(&self) -> Option<&NoteOutput> {
        let notes = if self.is_property { &self.data.properties } else { &self.data.diagnostics };
        notes.get(self.index)
    }

    /// Its `id`.
    pub fn id(&self) -> &str {
        self.data().map(|d| d.id.as_str()).unwrap_or_default()
    }

    /// Its language (`xml:lang`).
    pub fn language(&self) -> Option<&str> {
        self.data()?.rich.language.as_deref()
    }

    /// The text, with white space normalized.
    pub fn text(&self) -> String {
        chars::collapse_whitespace(&self.content.string_value())
    }

    /// A document node with the content: text and elements of SVRL or others.
    pub fn content(&self) -> &Node {
        &self.content
    }
}

/// An assertion that failed, or a report that is there.
#[derive(Clone, Debug)]
pub struct Finding {
    data: Arc<CheckOutput>,
    pattern: Arc<PatternInfo>,
    rule: Rule,
    node: Node,
    positions: Arc<Positions>,
    content: Node,
    role: Option<String>,
    flags: Vec<String>,
    severity: Option<String>,
    diagnostics: Vec<Note>,
    properties: Vec<Note>,
}

impl Finding {
    /// Whether it comes from an `assert` or a `report`.
    pub fn kind(&self) -> FindingKind {
        if self.data.is_report { FindingKind::SuccessfulReport } else { FindingKind::FailedAssert }
    }

    /// The message, with white space normalized.
    pub fn message(&self) -> String {
        chars::collapse_whitespace(&self.content.string_value())
    }

    /// A document node with the message: text and elements of SVRL or others.
    pub fn content(&self) -> &Node {
        &self.content
    }

    /// The `id` of the `assert` or `report`.
    pub fn id(&self) -> Option<&str> {
        self.data.id.as_deref()
    }

    /// Its `test`.
    pub fn test(&self) -> &str {
        &self.data.test
    }

    /// Its `role`.
    pub fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }

    /// The names in its `flag`.
    pub fn flags(&self) -> &[String] {
        &self.flags
    }

    /// Its `severity`.
    pub fn severity(&self) -> Option<&str> {
        self.severity.as_deref()
    }

    /// Whether `role`, `flag` or `severity` is this word, regardless of the
    /// case of letters. Schemas tell errors from warnings in one of the three.
    pub fn is_marked(&self, word: &str) -> bool {
        let words = self.role.iter().chain(&self.severity).chain(&self.flags);
        words.into_iter().any(|known| known.trim().eq_ignore_ascii_case(word))
    }

    /// The node that it is about: the context of the rule, or the `subject`.
    pub fn node(&self) -> &Node {
        &self.node
    }

    /// The place of the node as an XPath expression.
    pub fn location(&self) -> String {
        path_of(&self.node, &self.positions)
    }

    /// The line of the node, if the document was parsed with line numbers.
    pub fn line(&self) -> Option<u32> {
        match self.node.kind() {
            NodeKind::Element => self.node.line(),
            _ => self.node.parent()?.line(),
        }
    }

    /// The rule.
    pub fn rule(&self) -> &Rule {
        &self.rule
    }

    /// The `id` of the pattern or group.
    pub fn pattern_id(&self) -> Option<&str> {
        self.pattern.id.as_deref()
    }

    /// The diagnostics that the `assert` or `report` refers to.
    pub fn diagnostics(&self) -> &[Note] {
        &self.diagnostics
    }

    /// The properties that the `assert` or `report` refers to.
    pub fn properties(&self) -> &[Note] {
        &self.properties
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(id) = self.id() {
            write!(f, "{id}: ")?;
        }
        match self.message() {
            message if message.is_empty() => write!(f, "test=\"{}\"", self.test())?,
            message => f.write_str(&message)?,
        }
        write!(f, " (at {}", self.location())?;
        if let Some(line) = self.line() {
            write!(f, ", line {line}")?;
        }
        f.write_str(")")
    }
}

type Identity = (u64, u32, u32);

/// The positions of the children of nodes among those of the same kind and name. All findings of a report
/// share them: counting for each finding again would take the square of the number of children.
#[derive(Debug, Default)]
struct Positions(Mutex<HashMap<Identity, HashMap<Identity, usize>>>);

impl Positions {
    fn of(&self, node: &Node, parent: &Node) -> usize {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let children = known.entry(parent.identity()).or_insert_with(|| {
            let mut counts: HashMap<(NodeKind, Option<QName>), usize> = HashMap::new();
            let number = |child: Node| {
                let count = counts.entry((child.kind(), child.name().cloned())).or_default();
                *count += 1;
                (child.identity(), *count)
            };
            parent.children().map(number).collect()
        });
        children.get(&node.identity()).copied().unwrap_or(1)
    }
}

/// The path of a node, as `fn:path` gives it.
fn path_of(node: &Node, positions: &Positions) -> String {
    let mut steps = Vec::new();
    let mut current = node.clone();
    while let Some(parent) = current.parent() {
        let name = |q: &QName| format!("Q{{{}}}{}", q.namespace().unwrap_or_default(), q.local_name());
        let position = || positions.of(&current, &parent);
        steps.push(match (current.kind(), current.name()) {
            (NodeKind::Element, Some(q)) => format!("/{}[{}]", name(q), position()),
            (NodeKind::Attribute, Some(q)) if q.namespace().is_some() => format!("/@{}", name(q)),
            (NodeKind::Attribute, Some(q)) => format!("/@{}", q.local_name()),
            (NodeKind::Comment, _) => format!("/comment()[{}]", position()),
            (NodeKind::ProcessingInstruction, Some(q)) => {
                format!("/processing-instruction({})[{}]", q.local_name(), position())
            }
            (NodeKind::Namespace, Some(q)) => format!("/namespace::{}", q.local_name()),
            _ => format!("/text()[{}]", position()),
        });
        current = parent;
    }
    if current.kind() != NodeKind::Document {
        steps.push("Q{http://www.w3.org/2005/xpath-functions}root()".to_owned());
    } else if steps.is_empty() {
        steps.push("/".to_owned());
    }
    steps.reverse();
    steps.concat()
}

#[derive(Debug)]
enum Event {
    /// A pattern begins to be applied to a document with this URI.
    Active(Arc<PatternInfo>, Option<String>),
    Fired(Rule),
    /// The place in the findings.
    Found(usize),
}

/// The result of a validation.
#[derive(Debug)]
pub struct Report {
    header: Arc<Header>,
    events: Vec<Event>,
    findings: Vec<Finding>,
    positions: Arc<Positions>,
    fired: usize,
    warnings: Vec<String>,
    profile: Option<Profile>,
}

fn unexpected() -> Error {
    Error::unsupported("declarations of XSLT that change what rules yield")
}

/// Takes the parts of an array one after the other.
struct Parts<'a>(&'a [Sequence]);

impl Parts<'_> {
    fn next(&mut self) -> Option<Node> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        first.first().and_then(Item::as_node).cloned()
    }

    fn label(&mut self, label: &Labelled) -> Option<String> {
        match label {
            Labelled::Fixed(text) => text.clone(),
            Labelled::Dynamic => self.next().map(|n| n.string_value()).filter(|text| !text.is_empty()),
        }
    }

    fn flags(&mut self, label: &Labelled) -> Vec<String> {
        self.label(label).unwrap_or_default().split_whitespace().map(str::to_owned).collect()
    }
}

impl Report {
    pub(crate) fn new(header: Arc<Header>) -> Self {
        Self {
            header,
            events: Vec::new(),
            findings: Vec::new(),
            positions: Arc::default(),
            fired: 0,
            warnings: Vec::new(),
            profile: None,
        }
    }

    /// Adds where the time for a pattern went. Parts of the stylesheet that are not in the schema are left out.
    pub(crate) fn measured(&mut self, mut profile: Profile) {
        profile.retain(|entry| !entry.text().contains(OWN));
        self.profile.get_or_insert_default().add(profile);
    }

    /// Adds the warnings of the stylesheet for a pattern.
    pub(crate) fn warn(&mut self, warnings: &[String]) {
        self.warnings.extend(warnings.iter().map(|warning| match warning.strip_prefix(PATTERN_ERROR) {
            Some(error) => format!("a rule does not apply because of an error in its context: {error}"),
            None => warning.clone(),
        }));
    }

    /// Where the time went, if [`Validation::profile`](crate::Validation::profile) asked for it.
    pub fn profile(&self) -> Option<&Profile> {
        self.profile.as_ref()
    }

    /// Adds what the stylesheet of a pattern yielded. Anything that is not as
    /// expected is an error: a finding must not get lost.
    pub(crate) fn add(&mut self, pattern: &Arc<PatternInfo>, outputs: &[Output], value: &Sequence) -> Result<()> {
        let mut rule = None;
        let mut document = None;
        for item in value.iter() {
            let Item::Array(array) = item else { return Err(unexpected()) };
            let members: Vec<Sequence> = array.members().iter().cloned().collect();
            let [number, node, parts @ ..] = members.as_slice() else { return Err(unexpected()) };
            let number = number.first().and_then(|n| n.string_value().ok()).and_then(|n| n.parse::<usize>().ok());
            let node = node.first().and_then(Item::as_node).ok_or_else(unexpected)?;
            let mut parts = Parts(parts);
            match number.and_then(|n| outputs.get(n)) {
                Some(Output::Active) => {
                    document = node.root().document_uri().filter(|_| pattern.has_documents).map(str::to_owned);
                    self.events.push(Event::Active(Arc::clone(pattern), document.clone()));
                }
                Some(Output::Fired(data)) => {
                    let role = parts.label(&data.role);
                    let flags = parts.flags(&data.flag);
                    let fired = Rule { data: Arc::clone(data), role, flags, document: document.clone() };
                    self.events.push(Event::Fired(fired.clone()));
                    self.fired += 1;
                    rule = Some(fired);
                }
                Some(Output::Found(data)) => {
                    let rule = rule.as_ref().ok_or_else(unexpected)?;
                    self.events.push(Event::Found(self.findings.len()));
                    self.findings.push(self.finding(data, pattern, rule, node, parts).ok_or_else(unexpected)?);
                }
                None => return Err(unexpected()),
            }
        }
        Ok(())
    }

    fn finding(
        &self,
        data: &Arc<CheckOutput>,
        pattern: &Arc<PatternInfo>,
        rule: &Rule,
        node: &Node,
        mut parts: Parts<'_>,
    ) -> Option<Finding> {
        let content = parts.next()?;
        let role = parts.label(&data.role);
        let flags = parts.flags(&data.flag);
        let severity = parts.label(&data.severity);
        let mut notes = |count: usize, is_property: bool| -> Option<Vec<Note>> {
            let note = |index| Some(Note { data: Arc::clone(data), index, is_property, content: parts.next()? });
            (0..count).map(note).collect()
        };
        let diagnostics = notes(data.diagnostics.len(), false)?;
        let properties = notes(data.properties.len(), true)?;
        Some(Finding {
            data: Arc::clone(data),
            pattern: Arc::clone(pattern),
            rule: rule.clone(),
            node: node.clone(),
            positions: Arc::clone(&self.positions),
            content,
            role,
            flags,
            severity,
            diagnostics,
            properties,
        })
    }

    /// Whether nothing was found: no assertion failed, and there are no
    /// reports. Schemas can use reports and some assertions for hints; then
    /// look at [`Finding::kind`] or [`Finding::is_marked`].
    pub fn is_valid(&self) -> bool {
        self.findings.is_empty()
    }

    /// What was found, pattern by pattern.
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// How many times a rule was applied to a node. If it is 0, the schema may
    /// not be for this kind of document.
    pub fn fired_rules(&self) -> usize {
        self.fired
    }

    /// Errors in the contexts of rules. A rule does not apply to a node if there is an error in finding that out, such
    /// as in `context="invoice[xs:date(@date) gt $start]"` for a date that is none: XSLT says so for its patterns.
    /// That can hide what the rule would have found, so look at the warnings also if the document
    /// [is valid](Report::is_valid). There is one for each context with errors, for the first node. Errors in
    /// variables of patterns, phases and the schema are errors of the validation, also if only contexts use them.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The phase that was validated, `#ALL` for all patterns.
    pub fn phase(&self) -> &str {
        &self.header.phase
    }

    /// The report in the Schematron Validation Report Language.
    ///
    /// # Errors
    ///
    /// None in practice.
    pub fn to_svrl(&self) -> Result<Document> {
        let mut svrl = Svrl { tree: Tree::new(None, true, &XSLT), budget: WorkBudget::unlimited() };
        let header = &self.header;
        svrl.open(
            "schematron-output",
            &[
                ("title", header.title.as_deref()),
                ("phase", Some(header.phase.as_str())),
                ("schemaVersion", header.version.as_deref()),
                ("schematronEdition", header.edition.as_deref()),
            ],
        )?;
        for text in &header.paragraphs {
            svrl.open("text", &[])?;
            svrl.tree.text(text)?;
            svrl.tree.end()?;
        }
        for (prefix, uri) in &header.namespaces {
            svrl.open("ns-prefix-in-attribute-values", &[("prefix", Some(prefix)), ("uri", Some(uri))])?;
            svrl.tree.end()?;
        }
        for event in &self.events {
            match event {
                Event::Active(pattern, document) => svrl.active(pattern, document.as_deref())?,
                Event::Fired(rule) => svrl.fired(rule)?,
                Event::Found(index) => {
                    if let Some(finding) = self.findings.get(*index) {
                        svrl.found(finding)?;
                    }
                }
            }
        }
        svrl.tree.end()?;
        Ok(svrl.tree.finish()?.document().clone())
    }
}

struct Svrl {
    tree: Tree,
    budget: WorkBudget,
}

impl Svrl {
    fn open(&mut self, name: &str, attributes: &[(&str, Option<&str>)]) -> Result<()> {
        self.tree.start(&QName::with_prefix(Some("svrl"), Some(SVRL_NAMESPACE), name), true, false)?;
        for (name, value) in attributes {
            if let Some(value) = value {
                self.tree.attribute(&QName::local(name), value, None, (false, false))?;
            }
        }
        Ok(())
    }

    fn active(&mut self, pattern: &PatternInfo, document: Option<&str>) -> Result<()> {
        let attributes = [
            ("id", pattern.id.as_deref()),
            ("documents", document),
            ("name", pattern.title.as_deref()),
            ("role", pattern.role.as_deref()),
        ];
        self.open(if pattern.is_group { "active-group" } else { "active-pattern" }, &attributes)?;
        self.tree.end()
    }

    fn fired(&mut self, rule: &Rule) -> Result<()> {
        let flags = rule.flags.join(" ");
        let attributes = [
            ("id", rule.id()),
            ("context", Some(rule.context())),
            ("visit-each", rule.data.visit_each.as_deref()),
            ("role", rule.role()),
            ("flag", Some(flags.as_str()).filter(|f| !f.is_empty())),
            ("document", rule.document.as_deref()),
        ];
        self.open("fired-rule", &attributes)?;
        self.tree.end()
    }

    fn found(&mut self, finding: &Finding) -> Result<()> {
        let flags = finding.flags.join(" ");
        let location = finding.location();
        let attributes = [
            ("id", finding.id()),
            ("location", Some(location.as_str())),
            ("test", Some(finding.test())),
            ("role", finding.role()),
            ("flag", Some(flags.as_str()).filter(|f| !f.is_empty())),
            ("severity", finding.severity()),
        ];
        self.open(if finding.data.is_report { "successful-report" } else { "failed-assert" }, &attributes)?;
        for (name, notes) in [("diagnostic", &finding.diagnostics), ("property", &finding.properties)] {
            for note in notes {
                let Some(data) = note.data() else { continue };
                let attributes =
                    [(name, Some(note.id())), ("role", data.role.as_deref()), ("scheme", data.scheme.as_deref())];
                self.open(&format!("{name}-reference"), &attributes)?;
                self.text(&data.rich, &note.content)?;
                self.tree.end()?;
            }
        }
        self.text(&finding.data.rich, &finding.content)?;
        self.tree.end()
    }

    fn text(&mut self, rich: &Rich, content: &Node) -> Result<()> {
        let attributes = [("see", rich.see.as_deref()), ("icon", rich.icon.as_deref()), ("fpi", rich.fpi.as_deref())];
        self.open("text", &attributes)?;
        for (name, value) in [("lang", &rich.language), ("space", &rich.space)] {
            if let Some(value) = value {
                let name = QName::with_prefix(Some("xml"), Some(namespaces::XML), name);
                self.tree.attribute(&name, value, None, (false, false))?;
            }
        }
        self.tree.item(&Item::Node(content.clone()), &self.budget)?;
        self.tree.end()
    }
}
