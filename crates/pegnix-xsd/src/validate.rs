//! Validation of documents (XSD 1.1 Part 1 §3.3.4, §3.4.4, §5.2).
//!
//! One iterative pass walks the source tree, checks every element against
//! its governing declaration and type, and builds the typed copy. Identity
//! constraints and assertions need the typed values of whole subtrees, so
//! they run on the finished copy, and only if everything else is valid.

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use pegnix_xdm::chars::{collapse_whitespace, is_qname, is_xml_whitespace};
use pegnix_xdm::node::{AxisIter, NodeHandle};
use pegnix_xdm::schema::ValueContext;
use pegnix_xdm::{
    AtomicType, AtomicValue, CancellationToken, Document, DocumentBuilder, Error, ErrorCategory, Node, NodeKind,
    PegnixCode, QName, Result, SchemaType, WorkBudget, namespaces,
};

use crate::content::{Attribution, State};
use crate::facets::values_key;
use crate::identity;
use crate::model::{
    ANY_TYPE, AttributeId, Components, ContentType, Derivations, ElementId, TypeId, TypeKind, ValueConstraint,
    ValueName,
};
use crate::wildcard::Process;

/// How the document element is treated when the schema does not declare it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RootMode {
    /// It must be declared or name its type with `xsi:type`.
    #[default]
    Strict,
    /// It is accepted, and only declared descendants are validated.
    Lax,
}

/// Options for [`Schema::assess`](crate::Schema::assess).
#[derive(Clone, Debug)]
pub struct ValidationOptions {
    /// Treatment of undeclared document elements.
    pub root: RootMode,
    /// The type of the document element, instead of the one it is declared
    /// with.
    pub root_type: Option<QName>,
    /// Whether IDs must be unique and references to them have a target.
    pub check_ids: bool,
    /// Whether attributes `xml:id` are IDs without a declaration as well.
    pub xml_ids: bool,
    /// Validation stops after this many violations.
    pub max_violations: usize,
    /// Maximum number of steps (see [`WorkBudget`]), including those of
    /// assertions and patterns. Unlimited (`u64::MAX`) by default.
    pub max_steps: u64,
    /// Cancels the validation from another thread (`pgnx:PGNX0008`).
    pub cancellation: Option<CancellationToken>,
}

impl Default for ValidationOptions {
    fn default() -> Self {
        ValidationOptions {
            root: RootMode::Strict,
            root_type: None,
            check_ids: true,
            xml_ids: false,
            max_violations: 100,
            max_steps: u64::MAX,
            cancellation: None,
        }
    }
}

/// A way in which a document is not valid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// The violated validation rule of the XSD specification, such as
    /// `cvc-complex-type.2.4`.
    pub rule: &'static str,
    /// What is wrong.
    pub message: String,
    /// The path of the element, such as `/order/item[2]`.
    pub path: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {} (at {})", self.rule, self.message, self.path)
    }
}

/// The result of validating a document.
#[derive(Debug)]
pub struct Validation {
    document: Option<Document>,
    violations: Vec<Violation>,
}

impl Validation {
    /// Whether the document is valid.
    pub fn is_valid(&self) -> bool {
        self.violations.is_empty()
    }

    /// What is wrong with the document. Violations of identity constraints
    /// and assertions come last. Those that could be mere consequences of
    /// others are left out: assertions of elements that contain other
    /// violations, and references to keys in such elements.
    pub fn violations(&self) -> &[Violation] {
        &self.violations
    }

    /// The validated copy of the document, with type annotations, default
    /// values and normalized whitespace.
    ///
    /// # Errors
    ///
    /// `pgnx:PGNX0007` with the first violation if the document is not valid.
    pub fn into_document(self) -> Result<Document> {
        let more = match self.violations.len() {
            0 | 1 => String::new(),
            n => format!(" (and {} more)", n - 1),
        };
        match (self.document, self.violations.first()) {
            (Some(document), None) => Ok(document),
            (_, Some(v)) => Err(Error::pegnix(PegnixCode::InvalidDocument, format!("{v}{more}"))),
            (None, None) => Err(Error::pegnix(PegnixCode::InvalidDocument, "the document has no document element")),
        }
    }
}

/// The path of a node for messages.
fn path_of(node: &Node) -> String {
    let mut steps = Vec::new();
    let mut current = Some(node.clone());
    while let Some(n) = current {
        let parent = n.parent();
        if let (NodeKind::Element, Some(name)) = (n.kind(), n.name()) {
            let same = |c: &Node| c.kind() == NodeKind::Element && c.name() == Some(name);
            let siblings: Vec<Node> = parent.iter().flat_map(Node::children).filter(same).collect();
            let step = match siblings.iter().position(|s| *s == n) {
                Some(i) if siblings.len() > 1 => format!("{}[{}]", name.lexical(), i + 1),
                _ => name.lexical(),
            };
            steps.push(step);
        }
        current = parent;
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

/// An attribute value handed down to descendants for type alternatives.
type Inherited = Rc<Vec<(QName, String)>>;

/// What may be inside an element.
enum Expect {
    /// Not validated at all.
    Anything,
    Nothing,
    /// Nothing, because of `xsi:nil`.
    Nil,
    Text(Arc<SchemaType>),
    Elements {
        mixed: bool,
        /// `None` after a violation.
        state: Option<State>,
    },
}

/// The normalized value of an element, handed out in the parts of its text.
struct Divided(std::vec::IntoIter<char>);

impl Divided {
    /// What the next text node contributes: normalization only removes
    /// whitespace or turns it into spaces.
    fn part(&mut self, text: &str) -> String {
        let mut out = String::new();
        for c in text.chars() {
            let next = self.0.as_slice().first().copied();
            let stays = if is_xml_whitespace(c) { next.is_some_and(is_xml_whitespace) } else { next.is_some() };
            out.extend(if stays { self.0.next() } else { None });
        }
        out
    }
}

/// See [`Frame::divided`].
fn divided(node: &Node, ty: &Arc<SchemaType>, budget: &WorkBudget) -> Result<Option<Divided>> {
    if node.children().all(|c| matches!(c.kind(), NodeKind::Text | NodeKind::Element)) {
        return Ok(None);
    }
    let mut text = String::new();
    for child in node.children().filter(|c| c.kind() == NodeKind::Text) {
        text.push_str(&child.string_value_within(budget)?);
    }
    let resolve = |p: Option<&str>| resolve_prefix(node, p, budget);
    let value = ty.normalize(&text, &ValueContext::new(&resolve, budget));
    Ok(Some(Divided(value.chars().collect::<Vec<_>>().into_iter())))
}

struct Frame {
    source: Node,
    children: AxisIter,
    handle: NodeHandle,
    ty: TypeId,
    declaration: Option<ElementId>,
    expect: Expect,
    text: String,
    /// The normalized value of simple content that has comments or processing
    /// instructions, as far as it is not in the copy yet: its parts stay
    /// between them.
    divided: Option<Divided>,
    has_elements: bool,
    inherited: Inherited,
    /// The default value with the prefixes of the copy, if it has others.
    default: Option<String>,
    /// Namespaces declared in the copy for default values.
    added: Declarations,
}

type Declarations = Vec<(Option<String>, String)>;

/// How an element came to be allowed.
enum Binding {
    Root,
    Declared(ElementId),
    Wildcard(Process),
    /// After a violation in the parent's content.
    Unknown,
}

struct IdTable {
    /// The elements an identifier is bound to: the first one, and whether
    /// there are others.
    owners: HashMap<String, (Option<NodeHandle>, bool, Node)>,
    references: Vec<(String, Node)>,
}

struct Validator<'a> {
    schema: &'a Components,
    options: &'a ValidationOptions,
    budget: &'a WorkBudget,
    document: &'a Document,
    builder: DocumentBuilder,
    violations: Vec<Violation>,
    ids: IdTable,
    /// Elements whose type has assertions.
    assertions: Vec<(NodeHandle, TypeId, Node)>,
    /// Elements with identity constraints, children before parents.
    constraints: Vec<(NodeHandle, ElementId, Node)>,
    /// Elements declared nillable.
    nillable: Vec<NodeHandle>,
    /// Elements of the document with violations, and their ancestors once
    /// the elements were closed.
    broken: HashSet<Node>,
    damage: Damage,
}

/// What violations leave open for identity constraints and assertions.
#[derive(Default)]
struct Damage {
    /// Elements that contain violations.
    elements: Vec<NodeHandle>,
    /// Whether there are elements whose declaration or type is not known
    /// because of a violation, so that keys in them may be missing.
    unassessed: bool,
}

/// Violations after which it is still known how to assess the content.
fn is_local(rule: &str) -> bool {
    matches!(
        rule,
        "cvc-attribute.3"
            | "cvc-au"
            | "cvc-complex-type.2.3"
            | "cvc-complex-type.2.4"
            | "cvc-complex-type.3.2.2"
            | "cvc-complex-type.4"
            | "cvc-datatype-valid"
            | "cvc-elt.5.2.2"
            | "cvc-id.1"
            | "cvc-id.2"
            | "cvc-simple-type.3"
    )
}

/// Splits errors about a value from failures of the processor.
fn message_of(e: Error) -> Result<String> {
    if e.category() == ErrorCategory::Limit { Err(e) } else { Ok(e.message().to_owned()) }
}

pub(crate) fn validate(schema: &Components, document: &Document, options: &ValidationOptions) -> Result<Validation> {
    let budget = WorkBudget::new(options.max_steps).with_cancellation(options.cancellation.clone());
    validate_within(schema, document, options, &budget)
}

/// Like [`validate`], with steps from `budget` instead of those in `options`.
pub(crate) fn validate_within(
    schema: &Components,
    document: &Document,
    options: &ValidationOptions,
    budget: &WorkBudget,
) -> Result<Validation> {
    let mut v = Validator {
        schema,
        options,
        budget,
        document,
        builder: DocumentBuilder::new(),
        violations: Vec::new(),
        ids: IdTable { owners: HashMap::new(), references: Vec::new() },
        assertions: Vec::new(),
        constraints: Vec::new(),
        nillable: Vec::new(),
        broken: HashSet::new(),
        damage: Damage::default(),
    };
    if let Some(uri) = document.document_uri() {
        v.builder.set_document_uri(uri);
    }
    if let Some(uri) = document.base_uri() {
        v.builder.set_base_uri(uri);
    }
    for name in document.unparsed_entities() {
        v.builder.unparsed_entity(name, document.unparsed_entity(name).cloned().unwrap_or_default());
    }
    document.skipped_entities().for_each(|name| v.builder.skipped_entity(name));
    v.run()?;
    // Then the copy is not complete.
    let stopped = v.is_full();
    if options.check_ids {
        v.check_ids();
    }
    // Reports what `resolve_prefix` left to the next step.
    budget.spend(1)?;
    let Validator { builder, mut violations, assertions, constraints, nillable, damage, .. } = v;
    if stopped || (!violations.is_empty() && assertions.is_empty() && constraints.is_empty()) {
        return Ok(Validation { document: None, violations });
    }
    let typed = builder.finish()?;
    let mut post = PostCheck {
        schema,
        typed: &typed,
        violations: &mut violations,
        options,
        budget,
        damaged: damage.elements.iter().filter_map(|h| typed.node(*h)).collect(),
        unassessed: damage.unassessed,
        incomplete: HashSet::new(),
    };
    post.identity_constraints(&constraints, &nillable)?;
    post.assertions(&assertions)?;
    budget.spend(1)?;
    Ok(Validation { document: violations.is_empty().then_some(typed), violations })
}

impl Validator<'_> {
    fn report(&mut self, rule: &'static str, message: impl Into<String>, node: &Node) {
        self.broken.insert(node.clone());
        self.damage.unassessed |= !is_local(rule);
        if self.violations.len() < self.options.max_violations.max(1) {
            self.violations.push(Violation { rule, message: message.into(), path: path_of(node) });
        }
    }

    fn is_full(&self) -> bool {
        self.violations.len() >= self.options.max_violations.max(1)
    }

    fn run(&mut self) -> Result<()> {
        let mut stack: Vec<Frame> = Vec::new();
        for node in self.document.root().children() {
            match node.kind() {
                NodeKind::Element => {
                    let frame = self.open(&node, Binding::Root, None)?;
                    stack.push(frame);
                }
                NodeKind::Text => self.builder.copy_text(&node),
                _ => self.copy_other(&node)?,
            }
            while let Some(frame) = stack.last_mut() {
                if self.is_full() {
                    return Ok(());
                }
                self.budget.spend(1)?;
                match frame.children.next() {
                    Some(child) if child.kind() == NodeKind::Element => {
                        let binding = self.child_binding(frame, &child)?;
                        let next = self.open(&child, binding, Some(frame))?;
                        stack.push(next);
                    }
                    Some(child) if child.kind() == NodeKind::Text => self.child_text(frame, &child),
                    Some(child) => self.copy_other(&child)?,
                    None => {
                        let frame = stack.pop();
                        if let Some(frame) = frame {
                            let parent = stack.last().map(|p| p.handle);
                            self.close(frame, parent)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn copy_other(&mut self, node: &Node) -> Result<()> {
        match node.kind() {
            NodeKind::Comment => self.builder.comment(&node.string_value()),
            NodeKind::ProcessingInstruction => {
                let target = node.name().map(|n| n.local_name().to_owned()).unwrap_or_default();
                self.builder.processing_instruction(&target, &node.string_value())?;
                copy_entity_base(&mut self.builder, node);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn child_text(&mut self, frame: &mut Frame, child: &Node) {
        let text = child.string_value();
        match &frame.expect {
            Expect::Anything | Expect::Elements { mixed: true, .. } => {
                frame.text.push_str(&text);
                self.builder.copy_text(child);
            }
            Expect::Text(_) => {
                frame.text.push_str(&text);
                if let Some(value) = &mut frame.divided {
                    self.builder.text(&value.part(&text));
                }
            }
            Expect::Elements { .. } => {
                if !text.chars().all(is_xml_whitespace) {
                    self.report("cvc-complex-type.2.3", "text is not allowed in element-only content", &frame.source);
                }
            }
            Expect::Nothing => {
                self.report("cvc-complex-type.2.1", "the element must be empty", &frame.source);
                frame.expect = Expect::Anything;
            }
            Expect::Nil => {
                self.report("cvc-elt.3.2.1", "an element with xsi:nil='true' must be empty", &frame.source);
                frame.expect = Expect::Anything;
            }
        }
    }

    /// What allows `child` within the element of `frame`.
    fn child_binding(&mut self, frame: &mut Frame, child: &Node) -> Result<Binding> {
        frame.has_elements = true;
        let Some(name) = child.name() else { return Ok(Binding::Unknown) };
        match &mut frame.expect {
            Expect::Anything => return Ok(Binding::Wildcard(Process::Skip)),
            Expect::Nothing => {
                self.report("cvc-complex-type.2.1", "the element must be empty", &frame.source);
            }
            Expect::Nil => {
                self.report("cvc-elt.3.2.1", "an element with xsi:nil='true' must be empty", &frame.source);
            }
            Expect::Text(ty) => {
                let message = format!("{} does not allow child elements", ty.describe());
                let complex = self.schema.type_def(frame.ty).complex().is_some();
                self.report(if complex { "cvc-complex-type.2.2" } else { "cvc-type.3.1.2" }, message, &frame.source);
            }
            Expect::Elements { state, .. } => {
                let model = self.schema.type_def(frame.ty).complex().and_then(|c| c.model.as_ref());
                let (Some(current), Some(model)) = (state.take(), model) else { return Ok(Binding::Unknown) };
                // The work per child is limited, so that for the document is
                // proportional to its size.
                let mut work = usize::MAX;
                let step = model.step(self.schema, &current, name, &mut work)?;
                self.budget.spend_items(usize::MAX - work)?;
                if let Some((next, attribution)) = step {
                    *state = Some(next);
                    return Ok(match attribution {
                        Attribution::Element(id) => Binding::Declared(id),
                        Attribution::Wildcard(w) => Binding::Wildcard(w.process),
                    });
                }
                let expected = model.expected(self.schema, &current);
                let expected = if expected.is_empty() {
                    "no further elements are allowed".to_owned()
                } else {
                    format!("expected: {}", expected.join(", "))
                };
                let message = format!("the element {} is not allowed here; {expected}", name.readable());
                self.report("cvc-complex-type.2.4", message, child);
                return Ok(Binding::Unknown);
            }
        }
        frame.expect = Expect::Anything;
        Ok(Binding::Wildcard(Process::Skip))
    }

    /// Determines the governing declaration and type and opens the element.
    fn open(&mut self, node: &Node, binding: Binding, parent: Option<&Frame>) -> Result<Frame> {
        let Some(name) = node.name().cloned() else {
            return Err(Error::limit("an element without a name"));
        };
        let inherited = parent.map_or_else(Inherited::default, |p| Rc::clone(&p.inherited));
        let parent_type = parent.map(|p| p.ty);
        let global = self.schema.element_names.get(&name).copied();
        let (declaration, process) = match binding {
            Binding::Wildcard(Process::Skip) => return self.open_skipped(node, name, inherited),
            Binding::Declared(id) => (Some(id), Process::Strict),
            Binding::Wildcard(process) => (global, process),
            Binding::Root if self.options.root_type.is_some() => (None, Process::Strict),
            Binding::Root => {
                (global, if self.options.root == RootMode::Strict { Process::Strict } else { Process::Lax })
            }
            Binding::Unknown => {
                let local = parent_type
                    .and_then(|t| self.schema.type_def(t).complex())
                    .and_then(|c| c.local_elements.get(&name).copied());
                let declaration = local.or(global);
                self.damage.unassessed |= declaration.is_none();
                (declaration, Process::Lax)
            }
        };
        let specified = self.instance_type(node);
        let local_type = match (parent_type, &self.options.root_type) {
            (Some(parent), _) => self.schema.locally_declared(parent, &name),
            (None, Some(name)) => {
                let ty = self.schema.type_names.get(name).copied();
                if ty.is_none() {
                    self.report("cvc-type.1", format!("the type {} is not defined", name.readable()), node);
                }
                ty
            }
            (None, None) => None,
        };
        let mut nilled = false;
        let ty = match declaration {
            Some(id) => {
                let decl = self.schema.element(id);
                if decl.is_abstract {
                    self.report("cvc-elt.2", format!("the element {} is abstract", name.readable()), node);
                }
                nilled = self.check_nil(node, id);
                let selected = self.select_type(node, id, &inherited)?;
                let ty = self.override_type(node, specified, selected, decl.block);
                if let Some(local) = local_type.filter(|l| !self.schema.substitutable(ty, *l, Derivations::NONE)) {
                    let message = format!(
                        "the type {} is not derived from {}, the type declared for {} in the parent's type",
                        self.describe(ty),
                        self.describe(local),
                        name.readable()
                    );
                    self.report("cvc-complex-type.5", message, node);
                }
                ty
            }
            None => match (local_type, specified) {
                (Some(local), specified) => self.override_type(node, specified, local, Derivations::NONE),
                (None, Some(ty)) => ty,
                (None, None) => {
                    if process == Process::Strict {
                        let message = format!("there is no declaration of the element {}", name.readable());
                        let rule = if parent.is_none() { "cvc-elt.1" } else { "cvc-assess-elt.1" };
                        self.report(rule, message, node);
                    }
                    ANY_TYPE
                }
            },
        };
        self.start(node, name, declaration, ty, nilled, inherited)
    }

    fn describe(&self, ty: TypeId) -> String {
        self.schema.type_def(ty).xdm.describe()
    }

    /// The type named by `xsi:type`.
    fn instance_type(&mut self, node: &Node) -> Option<TypeId> {
        let attribute = node.attribute(Some(namespaces::XSI), "type")?;
        let text = collapse_whitespace(&attribute.string_value());
        let (prefix, local) = text.split_once(':').map_or((None, text.as_str()), |(p, l)| (Some(p), l));
        let uri = resolve_prefix(node, prefix, self.budget);
        if !is_qname(&text) || (prefix.is_some() && uri.is_none()) {
            self.report("cvc-elt.4.1", format!("xsi:type='{text}' is not a valid QName"), node);
            return None;
        }
        let ty = self.schema.type_names.get(&QName::new(uri.as_deref(), local)).copied();
        if ty.is_none() {
            self.report("cvc-elt.4.2", format!("the type {text} named by xsi:type is not defined"), node);
        }
        ty
    }

    /// The type after applying `xsi:type` (§3.3.4.2).
    fn override_type(&mut self, node: &Node, specified: Option<TypeId>, ty: TypeId, block: Derivations) -> TypeId {
        match specified {
            Some(s) if self.schema.substitutable(s, ty, block) => s,
            Some(s) => {
                let message = format!("the type {} cannot be used in place of {}", self.describe(s), self.describe(ty));
                self.report("cvc-elt.4.3", message, node);
                ty
            }
            None => ty,
        }
    }

    /// Whether the element is nilled.
    fn check_nil(&mut self, node: &Node, id: ElementId) -> bool {
        let Some(attribute) = node.attribute(Some(namespaces::XSI), "nil") else { return false };
        let decl = self.schema.element(id);
        if !decl.nillable {
            self.report("cvc-elt.3.1", format!("the element {} is not nillable", decl.name.readable()), node);
            return false;
        }
        // Other values are reported with the attributes.
        let nilled = matches!(collapse_whitespace(&attribute.string_value()).as_str(), "true" | "1");
        if nilled && decl.value.as_ref().is_some_and(|v| v.fixed) {
            self.report("cvc-elt.3.2.2", "an element with a fixed value cannot be nil", node);
        }
        nilled
    }

    /// Conditional type assignment (§3.12.4).
    fn select_type(&mut self, node: &Node, id: ElementId, inherited: &Inherited) -> Result<TypeId> {
        let schema = self.schema;
        let decl = schema.element(id);
        if decl.alternatives.is_empty() {
            return Ok(decl.ty);
        }
        let mut builder = DocumentBuilder::new();
        builder.parentless();
        if let Some(base) = node.base_uri() {
            builder.set_base_uri(&base);
        }
        let mut scope = node.in_scope_namespaces();
        self.budget.spend_items(scope.len())?;
        scope.retain(|(p, _)| p.as_deref() != Some("xml"));
        let mut attributes: Vec<(QName, String)> =
            node.attributes().filter_map(|a| a.name().map(|n| (n.clone(), a.string_value()))).collect();
        self.budget.spend_items(inherited.len() * attributes.len().div_ceil(32))?;
        for (name, value) in inherited.iter() {
            if !attributes.iter().any(|(n, _)| n == name) {
                let name = declare_prefix(name, &mut scope);
                attributes.push((name, value.clone()));
            }
        }
        let scope: Vec<(Option<&str>, &str)> = scope.iter().map(|(p, u)| (p.as_deref(), u.as_str())).collect();
        builder.start_element(decl_name(node), &scope)?;
        for (name, value) in attributes {
            builder.attribute(name, &value)?;
        }
        builder.end_element()?;
        let tree = builder.finish()?;
        for alternative in &decl.alternatives {
            let holds = match &alternative.test {
                Some(test) => test.holds_for_tree(&tree, &[], self.budget)?,
                None => true,
            };
            if holds {
                return Ok(alternative.ty);
            }
        }
        Ok(decl.ty)
    }

    fn open_skipped(&mut self, node: &Node, name: QName, inherited: Inherited) -> Result<Frame> {
        self.builder.start_element(name, &node.namespace_declarations())?;
        copy_entity_base(&mut self.builder, node);
        let handle = self.builder.last_node();
        for a in node.attributes() {
            if let Some(name) = a.name() {
                self.builder.attribute(name.clone(), &a.string_value())?;
            }
        }
        Ok(Frame {
            source: node.clone(),
            children: node.children(),
            handle,
            ty: ANY_TYPE,
            declaration: None,
            expect: Expect::Anything,
            text: String::new(),
            divided: None,
            has_elements: false,
            inherited,
            default: None,
            added: Vec::new(),
        })
    }

    fn start(
        &mut self,
        node: &Node,
        name: QName,
        declaration: Option<ElementId>,
        ty: TypeId,
        nilled: bool,
        inherited: Inherited,
    ) -> Result<Frame> {
        let schema = self.schema;
        let def = schema.type_def(ty);
        let mut defaults: Vec<(AttributeId, &ValueConstraint, bool)> = Vec::new();
        let uses = def.complex().map_or(&[][..], |c| &c.attributes);
        // Every use is looked up among the attributes and the reverse.
        self.budget.spend_items(uses.len() * (1 + node.attributes().count() / 16))?;
        for u in uses {
            let decl = schema.attribute(u.decl);
            let present = node.attribute(decl.name.namespace(), decl.name.local_name()).is_some();
            if u.required && !present {
                let message = format!("the attribute {} is missing", decl.name.readable());
                self.report("cvc-complex-type.4", message, node);
            }
            if let Some(value) = u.value.as_ref().filter(|_| !present && !u.required) {
                if decl.name.namespace() != Some(namespaces::XSI) {
                    defaults.push((u.decl, value, u.inheritable));
                }
            }
        }
        let content = declaration.and_then(|d| schema.element(d).value.as_ref()).filter(|v| {
            let has_content = |n: Node| matches!(n.kind(), NodeKind::Element | NodeKind::Text);
            !v.names.is_empty() && !nilled && !node.children().any(has_content)
        });
        // Default values may need namespace declarations, for the names of
        // attributes (namespace fixup, §3.4.5.1) and for the prefixes of
        // QNames, where it is implementation-dependent (§3.3.5.3).
        // Collecting what is in scope is expensive, defaults are rare.
        let mut needed: Vec<&ValueName> = Vec::new();
        for name in defaults.iter().map(|(_, v, _)| *v).chain(content).flat_map(|v| &v.names) {
            let bound = node.lookup_namespace_within(name.prefix.as_deref(), self.budget)?;
            if bound.unwrap_or_default() != name.namespace {
                needed.push(name);
            }
        }
        let mut scope: Declarations = Vec::new();
        if !needed.is_empty() || defaults.iter().any(|(id, ..)| schema.attribute(*id).name.namespace().is_some()) {
            scope = node.in_scope_namespaces();
            // Prefixes that are undeclared here (XML 1.1) are not free.
            let own = node.namespace_declarations().into_iter().filter(|(p, uri)| p.is_some() && uri.is_empty());
            scope.extend(own.map(|(p, uri)| (p.map(str::to_owned), uri.to_owned())));
            self.budget.spend_items(scope.len())?;
        }
        let known = scope.len();
        // Prefixes of values stay as they are, if possible.
        let other = !needed.is_empty();
        for name in needed {
            self.budget.spend_items(scope.len())?;
            if name.prefix.is_some() && !scope.iter().any(|(p, _)| *p == name.prefix) {
                scope.push((name.prefix.clone(), name.namespace.clone()));
            }
        }
        let content = match content.filter(|_| other) {
            Some(value) => value_in_scope(value, &mut scope, self.budget)?,
            None => None,
        };
        let mut renamed: Vec<(QName, AttributeId, &ValueConstraint, String, bool)> = Vec::new();
        for (id, value, inheritable) in defaults {
            let text = if other { value_in_scope(value, &mut scope, self.budget)? } else { None };
            let name = declare_prefix(&schema.attribute(id).name, &mut scope);
            renamed.push((name, id, value, text.unwrap_or_else(|| value.text.clone()), inheritable));
        }
        let added = scope.split_off(known);
        let mut declarations: Vec<(Option<&str>, &str)> = node.namespace_declarations();
        declarations.extend(added.iter().map(|(p, u)| (p.as_deref(), u.as_str())));
        self.builder.start_element(name, &declarations)?;
        copy_entity_base(&mut self.builder, node);
        let handle = self.builder.last_node();
        self.builder.annotate(handle, &def.xdm, nilled);

        let mut handed_down: Vec<(QName, String)> = Vec::new();
        for attribute in node.attributes() {
            self.budget.spend(1)?;
            if let Some(name) = attribute.name() {
                if self.attribute(node, handle, name, &attribute, ty)? {
                    handed_down.push((name.clone(), attribute.string_value()));
                }
            }
        }
        for (name, id, value, text, inheritable) in renamed {
            self.builder.attribute(name.clone(), &text)?;
            let attribute = self.builder.last_node();
            let xdm = &schema.type_def(schema.attribute(id).ty).xdm;
            self.builder.annotate(attribute, xdm, false);
            match xdm.parse(&text, &ValueContext::new(&|p| resolve_default(node, &added, p, self.budget), self.budget))
            {
                Ok(values) if values_key(&values) == value.key => {
                    self.record_values(&values, attribute, Some(handle), node);
                }
                // A QName that cannot be written here.
                Ok(_) => return Err(unresolvable_default(&name)),
                Err(e) if e.category() == ErrorCategory::Limit => return Err(e),
                Err(_) => return Err(unresolvable_default(&name)),
            }
            if inheritable {
                handed_down.push((name, text));
            }
        }
        let inherited = if handed_down.is_empty() {
            inherited
        } else {
            self.budget.spend_items(inherited.len() * handed_down.len().div_ceil(16))?;
            let mut all: Vec<(QName, String)> = inherited.as_ref().clone();
            all.retain(|(n, _)| !handed_down.iter().any(|(o, _)| o == n));
            all.extend(handed_down);
            Rc::new(all)
        };

        if let Some(decl) = declaration {
            if schema.element(decl).nillable {
                self.nillable.push(handle);
            }
        }
        let expect = match &def.kind {
            _ if nilled => Expect::Nil,
            TypeKind::Simple(_) => Expect::Text(Arc::clone(&def.xdm)),
            TypeKind::Complex(c) => {
                if c.is_abstract {
                    self.report("cvc-type.2", format!("the type {} is abstract", def.xdm.describe()), node);
                }
                match &c.content {
                    ContentType::Empty => Expect::Nothing,
                    ContentType::Simple(id) => Expect::Text(Arc::clone(&schema.type_def(*id).xdm)),
                    ContentType::Complex { mixed, .. } => {
                        Expect::Elements { mixed: *mixed, state: c.model.as_ref().map(|m| m.start()) }
                    }
                }
            }
        };
        if def.complex().is_some_and(|c| !c.assertions.is_empty()) {
            self.assertions.push((handle, ty, node.clone()));
        }
        Ok(Frame {
            source: node.clone(),
            children: node.children(),
            handle,
            ty,
            declaration,
            divided: match &expect {
                Expect::Text(ty) => divided(node, ty, self.budget)?,
                _ => None,
            },
            expect,
            text: String::new(),
            has_elements: false,
            inherited,
            default: content,
            added,
        })
    }

    /// Validates and copies one attribute; returns whether descendants
    /// inherit it.
    fn attribute(&mut self, node: &Node, owner: NodeHandle, name: &QName, source: &Node, ty: TypeId) -> Result<bool> {
        let schema = self.schema;
        let text = source.string_value();
        let complex = schema.type_def(ty).complex();
        let used = complex.and_then(|c| c.attributes.iter().find(|u| schema.attribute(u.decl).name == *name));
        let is_instance = name.namespace() == Some(namespaces::XSI)
            && matches!(name.local_name(), "type" | "nil" | "schemaLocation" | "noNamespaceSchemaLocation");
        let (id, value, inheritable) = if is_instance {
            match schema.attribute_names.get(name) {
                Some(id) => (*id, None, false),
                None => return Ok(false),
            }
        } else if let Some(u) = used {
            (u.decl, u.value.as_ref(), u.inheritable)
        } else {
            let wildcard = complex.and_then(|c| c.wildcard.as_ref());
            let Some(w) = wildcard.filter(|w| w.allows(name, || schema.is_global_attribute(name))) else {
                let rule = if complex.is_some() { "cvc-complex-type.3.2.2" } else { "cvc-type.3.1.1" };
                self.report(rule, format!("the attribute {} is not allowed here", name.readable()), node);
                return Ok(false);
            };
            match schema.attribute_names.get(name).filter(|_| w.process != Process::Skip) {
                Some(id) => {
                    let decl = schema.attribute(*id);
                    let local = schema.locally_declared_attribute(ty, name);
                    if local.is_some_and(|l| !schema.derives(decl.ty, l, Derivations::NONE)) {
                        let message =
                            format!("the type of the attribute {} conflicts with the base type", name.readable());
                        self.report("cvc-complex-type.5", message, node);
                    }
                    (*id, decl.value.as_ref(), decl.inheritable)
                }
                None => {
                    if w.process == Process::Strict {
                        let message = format!("there is no declaration of the attribute {}", name.readable());
                        self.report("cvc-complex-type.3.2.2", message, node);
                    }
                    self.builder.attribute(name.clone(), &text)?;
                    if self.options.xml_ids && name.is(Some(pegnix_xdm::namespaces::XML), "id") {
                        self.note_id(pegnix_xdm::chars::collapse_whitespace(&text), Some(owner), node);
                    }
                    return Ok(false);
                }
            }
        };
        let decl = schema.attribute(id);
        let xdm = &schema.type_def(decl.ty).xdm;
        let resolve = |p: Option<&str>| resolve_prefix(node, p, self.budget);
        let context = ValueContext::new(&resolve, self.budget);
        match xdm.parse(&text, &context) {
            Err(e) => {
                let message = format!("the attribute {} is not valid: {}", name.readable(), message_of(e)?);
                self.report("cvc-attribute.3", message, node);
            }
            Ok(values) => {
                self.builder.attribute(name.clone(), &xdm.normalize(&text, &context))?;
                let handle = self.builder.last_node();
                self.builder.annotate(handle, xdm, false);
                let fixed = [value, decl.value.as_ref()].into_iter().flatten().find(|v| v.fixed && !v.equals(&values));
                if let Some(v) = fixed {
                    let message = format!("the attribute {} must have the value '{}'", name.readable(), v.text);
                    self.report("cvc-au", message, node);
                }
                self.record_values(&values, handle, Some(owner), node);
            }
        }
        Ok(inheritable)
    }

    fn note_id(&mut self, id: String, owner: Option<NodeHandle>, node: &Node) {
        let entry = self.ids.owners.entry(id).or_insert_with(|| (owner, false, node.clone()));
        if owner.is_some() && entry.0 != owner {
            if entry.0.is_none() {
                entry.0 = owner;
            } else if !entry.1 {
                entry.1 = true;
                entry.2 = node.clone();
            }
        }
    }

    /// Notes ID, IDREF and ENTITY values.
    fn record_values(&mut self, values: &[AtomicValue], handle: NodeHandle, owner: Option<NodeHandle>, node: &Node) {
        let mut references = false;
        for value in values {
            let ty = value.atomic_type();
            if ty.derives_from(AtomicType::Id) {
                let id = value.string_value();
                if values.len() == 1 {
                    self.builder.mark_id(handle, owner.unwrap_or(handle), &id);
                }
                self.note_id(id, owner, node);
            } else if ty.derives_from(AtomicType::IdRef) {
                references = true;
                self.ids.references.push((value.string_value(), node.clone()));
            } else if ty.derives_from(AtomicType::Entity) && !self.document.has_unparsed_entity(&value.string_value()) {
                let message = format!("'{}' is not the name of an unparsed entity", value.string_value());
                self.report("cvc-simple-type.3", message, node);
            }
        }
        if references {
            self.builder.mark_idrefs(handle);
        }
    }

    fn close(&mut self, frame: Frame, parent: Option<NodeHandle>) -> Result<()> {
        let schema = self.schema;
        let Frame {
            source: node,
            handle,
            ty,
            declaration,
            expect,
            text,
            has_elements,
            added,
            divided,
            default: renamed,
            ..
        } = frame;
        let constraint = declaration.and_then(|d| schema.element(d).value.as_ref());
        let is_empty = !has_elements && text.is_empty();
        match expect {
            Expect::Anything | Expect::Nothing | Expect::Nil => {}
            Expect::Text(ty) => {
                let default = constraint.filter(|_| is_empty);
                let resolve = |p: Option<&str>| match default {
                    Some(_) => resolve_default(&node, &added, p, self.budget),
                    None => resolve_prefix(&node, p, self.budget),
                };
                let context = ValueContext::new(&resolve, self.budget);
                let text = default.map_or(text, |d| renamed.unwrap_or_else(|| d.text.clone()));
                match ty.parse(&text, &context) {
                    Err(e) => {
                        let message = format!("the content is not valid: {}", message_of(e)?);
                        if default.is_some_and(|d| is_valid_in_schema(&ty, d, self.budget)) {
                            let name = node.name().cloned().unwrap_or_else(|| QName::local("element"));
                            return Err(unresolvable_default(&name));
                        }
                        self.report("cvc-datatype-valid", message, &node);
                    }
                    Ok(values) => {
                        // Without a lexical mapping for the declared type,
                        // the constraint means what its text means for the
                        // actual type.
                        let equals = |v: &ValueConstraint| {
                            let unspecified =
                                declaration.is_some_and(|d| schema.has_unspecified_values(schema.element(d).ty));
                            v.equals(&values)
                                || (unspecified
                                    && ty.parse(&v.text, &context).is_ok_and(|w| values_key(&w) == values_key(&values)))
                        };
                        if let Some(v) = constraint.filter(|v| v.fixed && !equals(v)) {
                            let message = format!("the element must have the value '{}'", v.text);
                            self.report("cvc-elt.5.2.2", message, &node);
                        } else if let Some(d) = default.filter(|d| !d.equals(&values)) {
                            if values
                                .iter()
                                .any(|v| matches!(v.plain(), AtomicValue::QName(_) | AtomicValue::Notation(_)))
                            {
                                let name = node.name().cloned().unwrap_or_else(|| QName::local(&d.text));
                                return Err(unresolvable_default(&name));
                            }
                        }
                        if divided.is_none() || default.is_some() {
                            let normalized = ty.normalize(&text, &context);
                            if default.is_none() && normalized == text {
                                // Without nodes between it, this is one node.
                                let parts = node.children().filter(|c| c.kind() == NodeKind::Text);
                                parts.for_each(|part| self.builder.copy_text(&part));
                            } else {
                                self.builder.text(&normalized);
                            }
                        }
                        self.record_values(&values, handle, parent, &node);
                    }
                }
            }
            Expect::Elements { mixed, state } => {
                let model = schema.type_def(ty).complex().and_then(|c| c.model.as_ref());
                if let (Some(state), Some(model)) = (&state, model) {
                    if !model.accepts(state) {
                        let expected = model.expected(schema, state).join(", ");
                        let message = format!("the content is incomplete; expected: {expected}");
                        self.report("cvc-complex-type.2.4", message, &node);
                    }
                }
                if let Some(v) = constraint.filter(|_| !is_empty) {
                    if v.fixed && (has_elements || text != v.text) {
                        let message = format!("the element must have the value '{}'", v.text);
                        self.report("cvc-elt.5.2.2", message, &node);
                    }
                } else if let Some(v) = constraint {
                    if mixed {
                        self.builder.text(&v.text);
                    } else {
                        let message = "the default value does not fit the type given by xsi:type";
                        self.report("cvc-elt.5.1.1", message, &node);
                    }
                }
            }
        }
        self.builder.end_element()?;
        if self.broken.contains(&node) {
            self.damage.elements.push(handle);
            self.broken.extend(node.parent());
        }
        if let Some(id) = declaration.filter(|d| !schema.element(*d).constraints.is_empty()) {
            self.constraints.push((handle, id, node));
        }
        Ok(())
    }

    /// Validation Root Valid (ID/IDREF), §3.3.4.5.
    fn check_ids(&mut self) {
        let IdTable { owners, references } =
            std::mem::replace(&mut self.ids, IdTable { owners: HashMap::new(), references: Vec::new() });
        let mut problems: Vec<(Node, &'static str, String)> = Vec::new();
        for (id, (owner, duplicate, node)) in &owners {
            if owner.is_none() {
                problems.push((node.clone(), "cvc-id.1", format!("the ID '{id}' has no element to identify")));
            } else if *duplicate {
                problems.push((node.clone(), "cvc-id.2", format!("the ID '{id}' is used more than once")));
            }
        }
        for (id, node) in references {
            if !owners.contains_key(&id) {
                problems.push((node, "cvc-id.1", format!("there is no element with the ID '{id}'")));
            }
        }
        problems.sort();
        for (node, rule, message) in problems {
            self.report(rule, message, &node);
        }
    }
}

/// The namespace for `prefix` at `node`. Running out of steps reads as "not
/// declared" here: the next step fails, so that this is never reported.
fn resolve_prefix(node: &Node, prefix: Option<&str>, budget: &WorkBudget) -> Option<String> {
    node.lookup_namespace_within(prefix, budget).ok().flatten()
}

/// The same for a default value, for which the copy has the declarations
/// `added`.
fn resolve_default(node: &Node, added: &Declarations, prefix: Option<&str>, budget: &WorkBudget) -> Option<String> {
    resolve_prefix(node, prefix, budget).or_else(|| {
        let added = added.iter().find(|(p, _)| p.is_some() && p.as_deref() == prefix);
        added.map(|(_, uri)| uri.clone())
    })
}

fn unresolvable_default(name: &QName) -> Error {
    Error::unsupported(format!(
        "the default value of {} has a QName that cannot be written in this place of the document",
        name.readable()
    ))
}

/// Whether a default value is valid for the actual type with the namespaces
/// of the schema document.
fn is_valid_in_schema(ty: &Arc<SchemaType>, value: &ValueConstraint, budget: &WorkBudget) -> bool {
    let resolve = |prefix: Option<&str>| {
        let name = value.names.iter().find(|n| n.prefix.as_deref() == prefix);
        name.map(|n| n.namespace.clone()).filter(|uri| !uri.is_empty())
    };
    !value.names.is_empty() && ty.parse(&value.text, &ValueContext::new(&resolve, budget)).is_ok()
}

/// The text of a default value with other prefixes where those of the schema
/// document mean something else in `scope`; `None` if it stays the same. Names
/// without a namespace cannot have a prefix and are left alone.
fn value_in_scope(value: &ValueConstraint, scope: &mut Declarations, budget: &WorkBudget) -> Result<Option<String>> {
    let mut items: Vec<Cow<'_, str>> = Vec::new();
    for name in value.names.iter().filter(|n| !n.namespace.is_empty()) {
        budget.spend_items(scope.len())?;
        let bound = scope.iter().find(|(p, _)| *p == name.prefix).map(|(_, uri)| uri);
        if bound == Some(&name.namespace) || name.prefix.as_deref() == Some("xml") {
            continue;
        }
        if items.is_empty() {
            budget.spend_text(value.text.len())?;
            items = value.text.split_ascii_whitespace().map(Cow::Borrowed).collect();
        }
        if let Some(item) = items.get_mut(name.index) {
            let local = item.split_once(':').map_or(item.as_ref(), |(_, local)| local);
            let name = QName::with_prefix(name.prefix.as_deref(), Some(&name.namespace), local);
            *item = Cow::Owned(declare_prefix(&name, scope).lexical());
        }
    }
    Ok(if items.is_empty() { None } else { Some(items.join(" ")) })
}

/// Keeps the base URI of nodes that come from an external entity.
fn copy_entity_base(builder: &mut DocumentBuilder, node: &Node) {
    if let Some(uri) = node.entity_base_uri() {
        builder.set_node_base_uri(builder.last_node(), uri);
    }
}

fn decl_name(node: &Node) -> QName {
    node.name().cloned().unwrap_or_else(|| QName::local("element"))
}

/// Gives an attribute name a prefix that is bound to its namespace, adding
/// a declaration to `scope` if necessary.
fn declare_prefix(name: &QName, scope: &mut Vec<(Option<String>, String)>) -> QName {
    let Some(uri) = name.namespace() else { return QName::local(name.local_name()) };
    if uri == namespaces::XML {
        return QName::with_prefix(Some("xml"), Some(uri), name.local_name());
    }
    let known = scope.iter().find(|(p, u)| p.is_some() && u == uri).and_then(|(p, _)| p.clone());
    let prefix = known.unwrap_or_else(|| {
        let is_free = |p: &str| !scope.iter().any(|(known, _)| known.as_deref() == Some(p));
        let mut prefix = name.prefix().filter(|p| is_free(p)).map_or_else(|| "ns0".to_owned(), str::to_owned);
        let mut n = 0;
        while !is_free(&prefix) {
            n += 1;
            prefix = format!("ns{n}");
        }
        scope.push((Some(prefix.clone()), uri.to_owned()));
        prefix
    });
    QName::with_prefix(Some(&prefix), Some(uri), name.local_name())
}

/// The checks on the typed copy.
struct PostCheck<'a> {
    schema: &'a Components,
    typed: &'a Document,
    violations: &'a mut Vec<Violation>,
    options: &'a ValidationOptions,
    budget: &'a WorkBudget,
    /// Elements that contain violations found before.
    damaged: HashSet<Node>,
    /// See [`Damage::unassessed`].
    unassessed: bool,
    /// Constraints with nodes whose key sequence is not known.
    incomplete: HashSet<u32>,
}

/// The key sequences known at an element, for each constraint that a
/// keyref refers to, with the node each one identifies.
type Tables = HashMap<u32, HashMap<String, Node>>;

/// Combines the tables of sibling elements: key sequences that identify
/// different nodes in several of them are dropped (§3.11.5).
fn merge_siblings(tables: Vec<Tables>) -> Tables {
    let mut tables = tables.into_iter();
    let Some(mut out) = tables.next() else { return Tables::new() };
    let mut dropped: Vec<(u32, String)> = Vec::new();
    for other in tables {
        for (constraint, entries) in other {
            let known = out.entry(constraint).or_default();
            for (key, node) in entries {
                match known.get(&key) {
                    Some(n) if *n != node => dropped.push((constraint, key)),
                    Some(_) => {}
                    None => {
                        known.insert(key, node);
                    }
                }
            }
        }
    }
    for (constraint, key) in dropped {
        if let Some(entries) = out.get_mut(&constraint) {
            entries.remove(&key);
        }
    }
    out
}

/// The tables that the descendants of `ancestor` hand up to it.
fn lift(entries: Vec<(Node, Tables)>, ancestor: &Node, budget: &WorkBudget) -> Result<Tables> {
    let mut levels: std::collections::BTreeMap<usize, HashMap<Node, Vec<Tables>>> = std::collections::BTreeMap::new();
    for (node, tables) in entries {
        let mut depth = 0;
        let mut current = node.parent();
        while let Some(n) = current.filter(|n| n != ancestor) {
            budget.spend(1)?;
            depth += 1;
            current = n.parent();
        }
        levels.entry(depth).or_default().entry(node).or_default().push(tables);
    }
    let mut result = Vec::new();
    while let Some((depth, nodes)) = levels.pop_last() {
        for (node, tables) in nodes {
            budget.spend_items(tables.iter().flat_map(Tables::values).map(HashMap::len).sum())?;
            let merged = merge_siblings(tables);
            match node.parent().filter(|_| depth > 0) {
                Some(parent) => levels.entry(depth - 1).or_default().entry(parent).or_default().push(merged),
                None => result.push(merged),
            }
        }
    }
    Ok(merge_siblings(result))
}

impl PostCheck<'_> {
    fn report(&mut self, rule: &'static str, message: String, node: &Node) {
        if self.violations.len() < self.options.max_violations.max(1) {
            self.violations.push(Violation { rule, message, path: path_of(node) });
        }
    }

    /// Identity-constraint Satisfied (§3.11.4).
    fn identity_constraints(
        &mut self,
        elements: &[(NodeHandle, ElementId, Node)],
        nillable: &[NodeHandle],
    ) -> Result<()> {
        let schema = self.schema;
        let referenced: HashSet<u32> = schema
            .constraints
            .iter()
            .filter_map(|c| match c.kind {
                identity::ConstraintKind::Keyref(id) => Some(id.0),
                _ => None,
            })
            .collect();
        let nillable: HashSet<Node> = nillable.iter().filter_map(|h| self.typed.node(*h)).collect();
        // Tables of elements whose parents were not visited yet.
        let mut open: Vec<(Node, Tables)> = Vec::new();
        for (handle, declaration, _) in elements {
            let Some(element) = self.typed.node(*handle) else { continue };
            // Descendants were added last.
            let split = open.iter().rposition(|(n, _)| !element.is_ancestor_of(n)).map_or(0, |i| i + 1);
            let mut tables = lift(open.split_off(split), &element, self.budget)?;
            let constraints = &schema.element(*declaration).constraints;
            let mut keyrefs = Vec::new();
            for id in constraints {
                let constraint = &schema.constraints[id.index()];
                let (keys, complete) = self.key_sequences(&element, constraint, &nillable)?;
                if !complete {
                    self.incomplete.insert(id.0);
                }
                if let identity::ConstraintKind::Keyref(key) = constraint.kind {
                    keyrefs.push((constraint, key, keys));
                    continue;
                }
                let mut own: HashMap<String, Node> = HashMap::new();
                for (node, key) in keys {
                    match own.entry(key) {
                        Entry::Vacant(e) => {
                            e.insert(node);
                        }
                        Entry::Occupied(_) => {
                            let message = format!("two nodes have the same values for {}", constraint.name.readable());
                            self.report("cvc-identity-constraint.4", message, &node);
                        }
                    }
                }
                if referenced.contains(&id.0) {
                    tables.entry(id.0).or_default().extend(own);
                }
            }
            for (constraint, key, values) in keyrefs {
                if self.unassessed || self.incomplete.contains(&key.0) {
                    continue;
                }
                for (node, value) in values {
                    if !tables.get(&key.0).is_some_and(|t| t.contains_key(&value)) {
                        let message = format!("no key matches the reference {}", constraint.name.readable());
                        self.report("cvc-identity-constraint.4.3", message, &node);
                    }
                }
            }
            if !tables.is_empty() {
                open.push((element, tables));
            }
        }
        Ok(())
    }

    /// The qualified node set with the key sequence of each node, and
    /// whether those of all nodes are known.
    fn key_sequences(
        &mut self,
        element: &Node,
        constraint: &identity::Constraint,
        nillable: &HashSet<Node>,
    ) -> Result<(Vec<(Node, String)>, bool)> {
        let is_key = constraint.kind == identity::ConstraintKind::Key;
        let name = constraint.name.readable();
        let mut out = Vec::new();
        let mut complete = true;
        for target in identity::select(&constraint.selector, element, self.budget)? {
            if is_skipped(&target) {
                continue;
            }
            if self.damaged.contains(&target) {
                complete = false;
                continue;
            }
            let mut sequence = Some(String::new());
            for (i, field) in constraint.fields.iter().enumerate() {
                let mut value = None;
                for node in identity::select(field, &target, self.budget)? {
                    if is_skipped(&node) {
                        continue;
                    }
                    let is_simple = node.type_annotation().is_some_and(|t| t.text_type().is_some());
                    if !is_simple || value.is_some() {
                        if !self.unassessed {
                            let message = format!("field {} of {name} does not select a single simple value", i + 1);
                            self.report("cvc-identity-constraint.3", message, &target);
                        }
                        sequence = None;
                        break;
                    }
                    if is_key && nillable.contains(&node) {
                        let message = format!("field {} of the key {name} selects a nillable element", i + 1);
                        self.report("cvc-identity-constraint.4.2.3", message, &target);
                    }
                    if !node.is_nilled() {
                        value = Some(values_key(&node.typed_value_within(self.budget)?));
                    }
                }
                match (value, &mut sequence) {
                    (Some(v), Some(s)) => s.push_str(&format!("{}:{v}", v.len())),
                    (None, Some(_)) => {
                        if is_key && !self.unassessed {
                            let message = format!("field {} of the key {name} has no value", i + 1);
                            self.report("cvc-identity-constraint.4.2.1", message, &target);
                        }
                        sequence = None;
                    }
                    _ => {}
                }
                if sequence.is_none() {
                    break;
                }
            }
            if let Some(s) = sequence {
                out.push((target, s));
            }
        }
        Ok((out, complete))
    }

    /// Assertion Satisfied (§3.13.4.1).
    fn assertions(&mut self, elements: &[(NodeHandle, TypeId, Node)]) -> Result<()> {
        for (handle, ty, source) in elements {
            let (Some(node), Some(complex)) = (self.typed.node(*handle), self.schema.type_def(*ty).complex()) else {
                continue;
            };
            if self.damaged.contains(&node) {
                continue;
            }
            let tree = copy_typed(&node, self.budget)?;
            let is_simple = matches!(complex.content, ContentType::Simple(_));
            let value = if is_simple && !node.is_nilled() { node.typed_value_within(self.budget)? } else { Vec::new() };
            for assertion in &complex.assertions {
                if !assertion.holds_for_tree(&tree, &value, self.budget)? {
                    let message = format!("the assertion {} is not satisfied", assertion.source());
                    self.report("cvc-assertion", message, source);
                }
            }
        }
        Ok(())
    }
}

/// Whether a node of the typed copy was not validated.
fn is_skipped(node: &Node) -> bool {
    node.type_annotation().is_none_or(|t| {
        t.name.as_ref().is_some_and(|n| {
            n.is(Some(namespaces::XS), "untyped")
                || (node.kind() == NodeKind::Attribute && n.is(Some(namespaces::XS), "untypedAtomic"))
        })
    })
}

/// Copies an element of a typed tree as the root of its own, without
/// comments and processing instructions. The root itself has the type
/// `xs:anyType`, because its validity is not known yet (§3.13.4.1).
fn copy_typed(element: &Node, budget: &WorkBudget) -> Result<Document> {
    let mut builder = DocumentBuilder::new();
    builder.parentless();
    if let Some(base) = element.base_uri() {
        builder.set_base_uri(&base);
    }
    let scope = element.in_scope_namespaces();
    budget.spend_items(scope.len())?;
    let mut stack: Vec<(AxisIter, NodeHandle)> = Vec::new();
    let mut next = Some(element.clone());
    loop {
        budget.spend(1)?;
        if let Some(node) = next.take() {
            let is_root = stack.is_empty();
            let declarations: Vec<(Option<&str>, &str)> = if is_root {
                scope
                    .iter()
                    .filter(|(p, _)| p.as_deref() != Some("xml"))
                    .map(|(p, u)| (p.as_deref(), u.as_str()))
                    .collect()
            } else {
                node.namespace_declarations()
            };
            builder.start_element(decl_name(&node), &declarations)?;
            copy_entity_base(&mut builder, &node);
            let handle = builder.last_node();
            if is_root {
                builder.annotate(handle, &SchemaType::any_type(), false);
            } else if let Some(ty) = node.type_annotation().filter(|_| !is_skipped(&node)) {
                builder.annotate(handle, &ty, node.is_nilled());
            }
            if node.is_id() {
                let parent = stack.last().map_or(handle, |(_, parent)| *parent);
                builder.mark_id(handle, parent, &collapse_whitespace(&node.string_value()));
            }
            if node.is_idrefs() {
                builder.mark_idrefs(handle);
            }
            for a in node.attributes() {
                let Some(name) = a.name() else { continue };
                budget.spend(1)?;
                builder.attribute(name.clone(), &a.string_value())?;
                let attribute = builder.last_node();
                if let Some(ty) = a.type_annotation().filter(|_| !is_skipped(&a)) {
                    builder.annotate(attribute, &ty, false);
                }
                if a.is_id() {
                    builder.mark_id(attribute, handle, &collapse_whitespace(&a.string_value()));
                }
                if a.is_idrefs() {
                    builder.mark_idrefs(attribute);
                }
            }
            stack.push((node.children(), handle));
        }
        let Some((children, _)) = stack.last_mut() else { break };
        match children.next() {
            Some(child) if child.kind() == NodeKind::Element => next = Some(child),
            Some(child) if child.kind() == NodeKind::Text => builder.text(&child.string_value()),
            Some(_) => {}
            None => {
                builder.end_element()?;
                stack.pop();
                if stack.is_empty() {
                    break;
                }
            }
        }
    }
    builder.finish()
}
