//! Validation of documents (XSD 1.1 Part 1 §3.3.4, §3.4.4, §5.2).
//!
//! One iterative pass walks the source tree, checks every element against
//! its governing declaration and type, and passes the typed copy on to an
//! [`Output`]. Here that is a tree: identity constraints and assertions are
//! checked when it is finished, and only where everything else is valid. For
//! documents that are validated while they are read see `reading.rs`.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, OnceLock};

use nimloth_xdm::chars::{collapse_whitespace, is_qname, is_xml_whitespace};
use nimloth_xdm::node::{AxisIter, NodeHandle};
use nimloth_xdm::schema::{ParsedText, ValueContext};
use nimloth_xdm::{
    AtomicType, AtomicValue, CancellationToken, Document, DocumentBuilder, Error, ErrorCategory, NimlothCode, Node,
    NodeKind, QName, Result, SchemaType, WorkBudget, namespaces,
};

use crate::content::{Attribution, State};
use crate::facets::values_key;
use crate::identity::checker::{self, Checker, Problem};
use crate::model::{
    ANY_TYPE, AttributeId, Components, ContentType, Derivations, ElementId, TypeId, TypeKind, ValueConstraint,
    ValueName,
};
use crate::wildcard::Process;

/// How the document element is treated when the schema does not declare it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RootMode {
    /// It must be declared or name its type with `xsi:type`.
    #[default]
    Strict,
    /// It is accepted, and only declared descendants are validated.
    Lax,
}

/// Options for [`Schema::assess`](crate::Schema::assess).
#[non_exhaustive]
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
    /// Cancels the validation from another thread (`nmlt:NMLT0008`).
    pub cancellation: Option<CancellationToken>,
    /// Whether elements that a wildcard skips have the type `xs:anyType`, and not `xs:untyped`.
    pub(crate) types_skipped: bool,
}

/// Every method sets one option and returns the rest unchanged.
impl ValidationOptions {
    /// Sets [`root`](Self#structfield.root).
    #[must_use]
    pub fn root(mut self, root: RootMode) -> Self {
        self.root = root;
        self
    }

    /// Sets [`root_type`](Self#structfield.root_type).
    #[must_use]
    pub fn root_type(mut self, root_type: impl Into<Option<QName>>) -> Self {
        self.root_type = root_type.into();
        self
    }

    /// Sets [`check_ids`](Self#structfield.check_ids).
    #[must_use]
    pub fn check_ids(mut self, check_ids: bool) -> Self {
        self.check_ids = check_ids;
        self
    }

    /// Sets [`xml_ids`](Self#structfield.xml_ids).
    #[must_use]
    pub fn xml_ids(mut self, xml_ids: bool) -> Self {
        self.xml_ids = xml_ids;
        self
    }

    /// Sets [`max_violations`](Self#structfield.max_violations).
    #[must_use]
    pub fn max_violations(mut self, max_violations: usize) -> Self {
        self.max_violations = max_violations;
        self
    }

    /// Sets [`max_steps`](Self#structfield.max_steps).
    #[must_use]
    pub fn max_steps(mut self, max_steps: u64) -> Self {
        self.max_steps = max_steps;
        self
    }

    /// Sets [`cancellation`](Self#structfield.cancellation).
    #[must_use]
    pub fn cancellation(mut self, cancellation: impl Into<Option<CancellationToken>>) -> Self {
        self.cancellation = cancellation.into();
        self
    }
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
            types_skipped: false,
        }
    }
}

/// A way in which a document is not valid.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// The violated validation rule of the XSD specification, such as
    /// `cvc-complex-type.2.4`.
    pub rule: &'static str,
    /// What is wrong.
    pub message: String,
    /// The path of the element, such as `/order/item[2]`.
    pub path: String,
    /// The line of the element, if the document was parsed with
    /// `ParseOptions::line_numbers`.
    pub line: Option<u32>,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {} (at {}", self.rule, self.message, self.path)?;
        if let Some(line) = self.line {
            write!(f, ", line {line}")?;
        }
        f.write_str(")")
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
    /// `nmlt:NMLT0007` with the first violation if the document is not valid.
    pub fn into_document(self) -> Result<Document> {
        let more = match self.violations.len() {
            0 | 1 => String::new(),
            n => format!(" (and {} more)", n - 1),
        };
        match (self.document, self.violations.first()) {
            (Some(document), None) => Ok(document),
            (_, Some(v)) => Err(Error::nimloth(NimlothCode::InvalidDocument, format!("{v}{more}"))),
            (None, None) => Err(Error::nimloth(NimlothCode::InvalidDocument, "the document has no document element")),
        }
    }
}

/// The line of a node, or of the element that it is in.
pub(crate) fn line_of(node: &Node) -> Option<u32> {
    node.line().or_else(|| node.parent().filter(|_| node.kind() != NodeKind::Element)?.line())
}

/// The path of a node for messages.
pub(crate) fn path_of(node: &Node) -> String {
    Paths::default().of(node)
}

/// Paths of nodes in a tree that is complete. Many of them would take the square of the number of siblings if they were
/// counted for each one again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Paths {
    asked: usize,
    /// The elements in a node by their names, in document order.
    children: HashMap<Node, HashMap<QName, Vec<Node>>>,
}

impl Paths {
    /// For so many paths the siblings are counted each time, which takes no memory.
    const FEW: usize = 16;

    fn of(&mut self, node: &Node) -> String {
        self.asked += 1;
        let mut steps = Vec::new();
        let mut current = Some(node.clone());
        while let Some(n) = current {
            let parent = n.parent();
            if let (NodeKind::Element, Some(name)) = (n.kind(), n.name()) {
                let step = match parent.as_ref().and_then(|parent| self.position(&n, name, parent)) {
                    Some(i) => format!("{}[{i}]", name.lexical()),
                    None => name.lexical(),
                };
                steps.push(step);
            }
            current = parent;
        }
        steps.reverse();
        format!("/{}", steps.join("/"))
    }

    /// The position of an element among those with the same name, if there are others.
    fn position(&mut self, node: &Node, name: &QName, parent: &Node) -> Option<usize> {
        let elements = || parent.children().filter(|c| c.kind() == NodeKind::Element);
        if self.asked <= Self::FEW {
            let (mut count, mut position) = (0, None);
            for element in elements().filter(|c| c.name() == Some(name)) {
                count += 1;
                if element == *node {
                    position = Some(count);
                }
            }
            return position.filter(|_| count > 1);
        }
        let children = self.children.entry(parent.clone()).or_insert_with(|| {
            let mut children: HashMap<QName, Vec<Node>> = HashMap::new();
            for element in elements() {
                if let Some(name) = element.name() {
                    match children.get_mut(name) {
                        Some(same) => same.push(element),
                        None => drop(children.insert(name.clone(), vec![element])),
                    }
                }
            }
            children
        });
        let same = children.get(name).filter(|same| same.len() > 1)?;
        same.binary_search(node).ok().map(|i| i + 1)
    }
}

/// An attribute value handed down to descendants for type alternatives.
type Inherited = Arc<Vec<(QName, String)>>;

/// What may be inside an element.
#[derive(Clone)]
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
#[derive(Clone)]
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

/// Receives the typed copy of a document.
pub(crate) trait Output {
    /// Refers to a node of the copy.
    type Handle: Copy + PartialEq;
    /// Where a node of the source is, to report it later.
    type Place: Clone + Ord;

    fn place(node: &Node) -> Self::Place;
    /// Where that is, for messages.
    fn path(place: &Self::Place, paths: &mut Paths) -> String;
    fn line(place: &Self::Place) -> Option<u32>;
    fn path_of(node: &Node, paths: &mut Paths) -> String;

    fn start_element(&mut self, name: QName, namespaces: &[(Option<&str>, &str)]) -> Result<()>;
    fn attribute(&mut self, name: QName, value: &str) -> Result<()>;
    fn text(&mut self, text: &str);
    fn comment(&mut self, text: &str) -> Result<()>;
    fn processing_instruction(&mut self, target: &str, data: &str) -> Result<()>;
    /// The element, attribute or other node that was added last.
    fn last_node(&self) -> Self::Handle;
    /// Keeps what else the source knows about the node that was added last.
    fn describe(&mut self, source: &Node);
    fn annotate(&mut self, node: Self::Handle, ty: &Arc<SchemaType>, nilled: bool);
    fn mark_id(&mut self, node: Self::Handle, owner: Self::Handle, id: &str);
    fn mark_idrefs(&mut self, node: Self::Handle);

    /// A violation was found in the content.
    fn damaged(&mut self) {}

    /// Copies a text node of the source.
    fn copy_text(&mut self, node: &Node) {
        self.text(&node.string_value());
    }

    /// The values of the attribute that was added last.
    fn attribute_values(&mut self, _values: Vec<AtomicValue>) {}

    /// The element has all of its attributes.
    fn started(&mut self, _element: &Started<'_, Self::Handle>, _budget: &WorkBudget) -> Result<()> {
        Ok(())
    }

    /// Ends the innermost element. `values` are those of simple content. What
    /// is returned are further violations with their paths.
    fn end_element(
        &mut self,
        schema: &Components,
        source: &Node,
        values: Option<&[AtomicValue]>,
        budget: &WorkBudget,
    ) -> Result<Vec<Violation>>;
}

/// An element of the copy that starts.
pub(crate) struct Started<'a, H> {
    pub schema: &'a Components,
    pub source: &'a Node,
    pub handle: H,
    pub declaration: Option<ElementId>,
    /// `None` if it is not validated.
    pub ty: Option<TypeId>,
    pub nilled: bool,
}

/// The copy as a tree, with what has to be checked when it is finished.
struct Tree {
    builder: DocumentBuilder,
    /// Elements whose type has assertions.
    assertions: Vec<(NodeHandle, TypeId, Node)>,
    /// Elements with identity constraints.
    constraints: Vec<(NodeHandle, ElementId)>,
    /// Elements declared nillable.
    nillable: Vec<NodeHandle>,
}

impl Output for Tree {
    type Handle = NodeHandle;
    type Place = Node;

    fn place(node: &Node) -> Node {
        node.clone()
    }

    fn path(place: &Node, paths: &mut Paths) -> String {
        paths.of(place)
    }

    fn line(place: &Node) -> Option<u32> {
        line_of(place)
    }

    fn path_of(node: &Node, paths: &mut Paths) -> String {
        paths.of(node)
    }

    fn start_element(&mut self, name: QName, namespaces: &[(Option<&str>, &str)]) -> Result<()> {
        self.builder.start_element(name, namespaces)
    }

    fn attribute(&mut self, name: QName, value: &str) -> Result<()> {
        self.builder.attribute(name, value)
    }

    fn text(&mut self, text: &str) {
        self.builder.text(text);
    }

    fn copy_text(&mut self, node: &Node) {
        self.builder.copy_text(node);
    }

    fn comment(&mut self, text: &str) -> Result<()> {
        self.builder.comment(text)
    }

    fn processing_instruction(&mut self, target: &str, data: &str) -> Result<()> {
        self.builder.processing_instruction(target, data)
    }

    fn last_node(&self) -> NodeHandle {
        self.builder.last_node()
    }

    fn describe(&mut self, source: &Node) {
        copy_entity_base(&mut self.builder, source);
        if let Some(line) = source.line() {
            self.builder.set_line(self.builder.last_element(), line);
        }
    }

    fn annotate(&mut self, node: NodeHandle, ty: &Arc<SchemaType>, nilled: bool) {
        self.builder.annotate(node, ty, nilled);
    }

    fn mark_id(&mut self, node: NodeHandle, owner: NodeHandle, id: &str) {
        self.builder.mark_id(node, owner, id);
    }

    fn mark_idrefs(&mut self, node: NodeHandle) {
        self.builder.mark_idrefs(node);
    }

    fn started(&mut self, element: &Started<'_, NodeHandle>, _budget: &WorkBudget) -> Result<()> {
        let schema = element.schema;
        if let Some(id) = element.declaration {
            let declaration = schema.element(id);
            if declaration.nillable {
                self.nillable.push(element.handle);
            }
            if !declaration.constraints.is_empty() {
                self.constraints.push((element.handle, id));
            }
        }
        if let Some(ty) = element.ty.filter(|t| has_assertions(schema, *t)) {
            self.assertions.push((element.handle, ty, element.source.clone()));
        }
        Ok(())
    }

    fn end_element(
        &mut self,
        _schema: &Components,
        _source: &Node,
        _values: Option<&[AtomicValue]>,
        _budget: &WorkBudget,
    ) -> Result<Vec<Violation>> {
        self.builder.end_element()?;
        Ok(Vec::new())
    }
}

pub(crate) fn has_assertions(schema: &Components, ty: TypeId) -> bool {
    schema.type_def(ty).complex().is_some_and(|c| !c.assertions.is_empty())
}

/// An open element.
#[derive(Clone)]
pub(crate) struct Frame<H> {
    source: Node,
    children: AxisIter,
    handle: H,
    ty: TypeId,
    declaration: Option<ElementId>,
    expect: Expect,
    /// The text so far, if it matters later.
    text: String,
    has_text: bool,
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

impl<H: Copy> Frame<H> {
    pub fn source(&self) -> &Node {
        &self.source
    }

    pub fn handle(&self) -> H {
        self.handle
    }
}

type Declarations = Vec<(Option<String>, String)>;

/// How an element came to be allowed.
pub(crate) enum Binding {
    Root,
    Declared(ElementId),
    Wildcard(Process),
    /// After a violation in the parent's content.
    Unknown,
}

/// An element that an identifier is bound to, whether there are others, and
/// where it is, or the second one.
type Owner<O> = (Option<<O as Output>::Handle>, bool, <O as Output>::Place);

struct IdTable<O: Output> {
    owners: HashMap<String, Owner<O>>,
    /// Those that had no target when they were found.
    references: Vec<(String, O::Place)>,
}

impl<O: Output> Default for IdTable<O> {
    fn default() -> Self {
        Self { owners: HashMap::new(), references: Vec::new() }
    }
}

impl<O: Output> Clone for IdTable<O> {
    fn clone(&self) -> Self {
        Self { owners: self.owners.clone(), references: self.references.clone() }
    }
}

/// What is known so far about a document.
pub(crate) struct Progress<O: Output> {
    pub out: O,
    pub violations: Vec<Violation>,
    ids: IdTable<O>,
    /// Elements of the document with violations, and their ancestors once
    /// the elements were closed.
    pub broken: HashSet<Node>,
    damage: Damage<O::Handle>,
    /// Types for values of a certain member of a union, by the addresses of both (see [`Validator::type_for`]).
    narrowed: HashMap<(usize, usize), Arc<SchemaType>>,
    paths: Paths,
}

impl<O: Output> Progress<O> {
    pub fn new(out: O) -> Self {
        let damage = Damage { elements: Vec::new(), unassessed: false };
        Self {
            out,
            violations: Vec::new(),
            ids: IdTable::default(),
            broken: HashSet::new(),
            damage,
            narrowed: HashMap::new(),
            paths: Paths::default(),
        }
    }
}

impl<O: Output + Clone> Clone for Progress<O> {
    fn clone(&self) -> Self {
        Self {
            out: self.out.clone(),
            violations: self.violations.clone(),
            ids: self.ids.clone(),
            broken: self.broken.clone(),
            damage: self.damage.clone(),
            narrowed: self.narrowed.clone(),
            paths: self.paths.clone(),
        }
    }
}

/// Checks the parts of a document one after the other.
pub(crate) struct Validator<'a, O: Output> {
    pub schema: &'a Components,
    pub options: &'a ValidationOptions,
    pub budget: &'a WorkBudget,
    /// Whether the document has an unparsed entity with a name.
    pub is_entity: &'a dyn Fn(&str) -> bool,
    pub progress: &'a mut Progress<O>,
}

/// What violations leave open for identity constraints and assertions.
#[derive(Clone)]
struct Damage<H> {
    /// Elements that contain violations.
    elements: Vec<H>,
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
    let mut builder = DocumentBuilder::new();
    if let Some(uri) = document.document_uri() {
        builder.set_document_uri(uri);
    }
    if let Some(uri) = document.base_uri() {
        builder.set_base_uri(uri);
    }
    for name in document.unparsed_entities() {
        builder.unparsed_entity(name, document.unparsed_entity(name).cloned().unwrap_or_default());
    }
    document.skipped_entities().for_each(|name| builder.skipped_entity(name));
    let mut progress =
        Progress::new(Tree { builder, assertions: Vec::new(), constraints: Vec::new(), nillable: Vec::new() });
    let is_entity = |name: &str| document.has_unparsed_entity(name);
    let mut v = Validator { schema, options, budget, is_entity: &is_entity, progress: &mut progress };
    v.run(&document.clone().detached())?;
    // Then the copy is not complete.
    let stopped = v.is_full();
    if options.check_ids {
        v.check_ids();
    }
    // Reports what `resolve_prefix` left to the next step.
    budget.spend(1)?;
    let Progress { out, mut violations, damage, .. } = progress;
    let Tree { builder, assertions, constraints, nillable } = out;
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
        paths: Paths::default(),
    };
    post.identity_constraints(&constraints, &nillable, damage.unassessed)?;
    post.assertions(&assertions)?;
    budget.spend(1)?;
    Ok(Validation { document: violations.is_empty().then_some(typed), violations })
}

impl<O: Output> Validator<'_, O> {
    fn report(&mut self, rule: &'static str, message: impl Into<String>, node: &Node) {
        self.progress.broken.insert(node.clone());
        self.progress.out.damaged();
        self.progress.damage.unassessed |= !is_local(rule);
        self.add(rule, message.into(), |paths| (O::path_of(node, paths), line_of(node)));
    }

    fn add(&mut self, rule: &'static str, message: String, place: impl FnOnce(&mut Paths) -> (String, Option<u32>)) {
        if self.progress.violations.len() < self.options.max_violations.max(1) {
            let (path, line) = place(&mut self.progress.paths);
            self.progress.violations.push(Violation { rule, message, path, line });
        }
    }

    pub fn is_full(&self) -> bool {
        self.progress.violations.len() >= self.options.max_violations.max(1)
    }

    fn run(&mut self, document: &Document) -> Result<()> {
        let mut stack: Vec<Frame<O::Handle>> = Vec::new();
        for node in document.root().children() {
            match node.kind() {
                NodeKind::Element => {
                    let frame = self.open(&node, false, Binding::Root, None)?;
                    stack.push(frame);
                }
                NodeKind::Text => self.progress.out.copy_text(&node),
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
                        let next = self.open(&child, false, binding, Some(frame))?;
                        stack.push(next);
                    }
                    Some(child) if child.kind() == NodeKind::Text => {
                        self.child_text(frame, &child.string_value(), Some(&child));
                    }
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

    /// Goes through the children of an element that are in its tree, up to the
    /// first element.
    pub fn leading(&mut self, frame: &mut Frame<O::Handle>) -> Result<()> {
        while let Some(child) = frame.children.next() {
            self.budget.spend(1)?;
            match child.kind() {
                NodeKind::Text => self.child_text(frame, &child.string_value(), Some(&child)),
                _ => self.copy_other(&child)?,
            }
        }
        Ok(())
    }

    pub fn copy_other(&mut self, node: &Node) -> Result<()> {
        match node.kind() {
            NodeKind::Comment => self.progress.out.comment(&node.string_value()),
            NodeKind::ProcessingInstruction => {
                let target = node.name().map(|n| n.local_name().to_owned()).unwrap_or_default();
                self.progress.out.processing_instruction(&target, &node.string_value())?;
                self.progress.out.describe(node);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Text in an element, which is `child` if that is a node in its tree.
    pub fn child_text(&mut self, frame: &mut Frame<O::Handle>, text: &str, child: Option<&Node>) {
        match &frame.expect {
            Expect::Anything | Expect::Elements { mixed: true, .. } => {
                frame.has_text = true;
                // Only a fixed value is compared with it.
                if frame.declaration.is_some_and(|d| self.schema.element(d).value.is_some()) {
                    frame.text.push_str(text);
                }
                match child {
                    Some(child) => self.progress.out.copy_text(child),
                    None => self.progress.out.text(text),
                }
            }
            Expect::Text(_) => {
                frame.has_text = true;
                frame.text.push_str(text);
                if let Some(value) = &mut frame.divided {
                    self.progress.out.text(&value.part(text));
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
    pub fn child_binding(&mut self, frame: &mut Frame<O::Handle>, child: &Node) -> Result<Binding> {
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
    /// `goes_on` says whether it has content that is not in its tree yet.
    pub fn open(
        &mut self,
        node: &Node,
        goes_on: bool,
        binding: Binding,
        parent: Option<&Frame<O::Handle>>,
    ) -> Result<Frame<O::Handle>> {
        let Some(name) = node.name().cloned() else {
            return Err(Error::limit("an element without a name"));
        };
        let inherited = parent.map_or_else(Inherited::default, |p| Arc::clone(&p.inherited));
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
                self.progress.damage.unassessed |= declaration.is_none();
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
                    let (found, name) = (self.describe(ty), name.readable());
                    let message = match &*found {
                        // Schemas use it to rule elements out.
                        "xs:error" => {
                            format!("the alternatives for the type of {name} do not allow the element (xs:error)")
                        }
                        _ => format!(
                            "the type {found} is not derived from {}, the type declared for {name} in the parent's type",
                            self.describe(local)
                        ),
                    };
                    self.report("cvc-complex-type.5", message, node);
                }
                ty
            }
            None => match (local_type, specified) {
                (Some(local), specified) => self.override_type(node, specified, local, Derivations::NONE),
                (None, Some(ty)) => ty,
                (None, None) => {
                    // That the type is not known was said above.
                    let is_known = parent.is_none() && self.options.root_type.is_some();
                    if process == Process::Strict && !is_known {
                        let message = format!("there is no declaration of the element {}", name.readable());
                        let rule = if parent.is_none() { "cvc-elt.1" } else { "cvc-assess-elt.1" };
                        self.report(rule, message, node);
                    }
                    ANY_TYPE
                }
            },
        };
        self.start(node, goes_on, name, (declaration, ty, nilled), inherited)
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
        if let Some(base) = node.outer_base_uri_within(self.budget)? {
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

    fn open_skipped(&mut self, node: &Node, name: QName, inherited: Inherited) -> Result<Frame<O::Handle>> {
        self.progress.out.start_element(name, &node.namespace_declarations())?;
        self.progress.out.describe(node);
        let handle = self.progress.out.last_node();
        if self.options.types_skipped {
            self.progress.out.annotate(handle, skipped_type(), false);
        }
        for a in node.attributes() {
            if let Some(name) = a.name() {
                self.progress.out.attribute(name.clone(), &a.string_value())?;
            }
        }
        let element = Started { schema: self.schema, source: node, handle, declaration: None, ty: None, nilled: false };
        self.progress.out.started(&element, self.budget)?;
        Ok(Frame {
            source: node.clone(),
            children: node.children(),
            handle,
            ty: ANY_TYPE,
            declaration: None,
            expect: Expect::Anything,
            text: String::new(),
            has_text: false,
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
        goes_on: bool,
        name: QName,
        (declaration, ty, nilled): (Option<ElementId>, TypeId, bool),
        inherited: Inherited,
    ) -> Result<Frame<O::Handle>> {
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
            !v.names.is_empty() && !nilled && !goes_on && !node.children().any(has_content)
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
        self.progress.out.start_element(name, &declarations)?;
        self.progress.out.describe(node);
        let handle = self.progress.out.last_node();
        self.progress.out.annotate(handle, &def.xdm, nilled);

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
            self.progress.out.attribute(name.clone(), &text)?;
            let attribute = self.progress.out.last_node();
            let xdm = &schema.type_def(schema.attribute(id).ty).xdm;
            let resolve = |p: Option<&str>| resolve_default(node, &added, p, self.budget);
            let context = ValueContext::new(&resolve, self.budget);
            let source = value.source.as_deref().unwrap_or(&text);
            match xdm.parse_whole(source, &context) {
                Ok(parsed) if values_key(&parsed.values) == value.key => {
                    let ty = self.type_for(xdm, xdm, source, &parsed, &context)?;
                    self.progress.out.annotate(attribute, &ty, false);
                    self.record_values(&parsed.values, attribute, Some(handle), node);
                    self.progress.out.attribute_values(parsed.values);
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
            Arc::new(all)
        };

        self.progress
            .out
            .started(&Started { schema, source: node, handle, declaration, ty: Some(ty), nilled }, self.budget)?;
        // Also without content the element has to be valid against its type (cvc-elt.5.2.1).
        if def.complex().is_some_and(|c| c.is_abstract) {
            self.report("cvc-type.2", format!("the type {} is abstract", def.xdm.describe()), node);
        }
        let expect = match &def.kind {
            _ if nilled => Expect::Nil,
            TypeKind::Simple(_) => Expect::Text(Arc::clone(&def.xdm)),
            TypeKind::Complex(c) => match &c.content {
                ContentType::Empty => Expect::Nothing,
                ContentType::Simple(id) => Expect::Text(Arc::clone(&schema.type_def(*id).xdm)),
                ContentType::Complex { mixed, .. } => {
                    Expect::Elements { mixed: *mixed, state: c.model.as_ref().map(|m| m.start()) }
                }
            },
        };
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
            has_text: false,
            has_elements: false,
            inherited,
            default: content,
            added,
        })
    }

    /// Validates and copies one attribute; returns whether descendants
    /// inherit it.
    fn attribute(&mut self, node: &Node, owner: O::Handle, name: &QName, source: &Node, ty: TypeId) -> Result<bool> {
        let schema = self.schema;
        let text = source.string_value();
        let complex = schema.type_def(ty).complex();
        let used = complex.and_then(|c| c.attributes.iter().find(|u| schema.attribute(u.decl).name == *name));
        let is_instance = name.namespace() == Some(namespaces::XSI)
            && matches!(name.local_name(), "type" | "nil" | "schemaLocation" | "noNamespaceSchemaLocation");
        // Its declaration or type, the value that the use of it has, and whether it is inheritable.
        let (id, value, inheritable) = if is_instance {
            match schema.attribute_names.get(name) {
                Some(id) => (Ok(*id), None, false),
                None => return Ok(false),
            }
        } else if let Some(u) = used {
            (Ok(u.decl), u.value.as_ref(), u.inheritable)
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
                    (Ok(*id), decl.value.as_ref(), decl.inheritable)
                }
                // Without a declaration it has the type xs:ID (XQuery §3.21, XSLT §25.4.3).
                None if self.options.xml_ids && name.is(Some(nimloth_xdm::namespaces::XML), "id") => {
                    (Err(SchemaType::of_atomic(AtomicType::Id)), None, false)
                }
                None => {
                    if w.process == Process::Strict {
                        let message = format!("there is no declaration of the attribute {}", name.readable());
                        self.report("cvc-complex-type.3.2.2", message, node);
                    }
                    self.progress.out.attribute(name.clone(), &text)?;
                    return Ok(false);
                }
            }
        };
        let (xdm, declared) = match &id {
            Ok(id) => {
                let decl = schema.attribute(*id);
                (&schema.type_def(decl.ty).xdm, decl.value.as_ref())
            }
            Err(ty) => (ty, None),
        };
        let resolve = |p: Option<&str>| resolve_prefix(node, p, self.budget);
        let context = ValueContext::new(&resolve, self.budget);
        match xdm.parse_whole(&text, &context) {
            Err(e) => {
                let message = format!("the attribute {} is not valid: {}", name.readable(), message_of(e)?);
                self.report("cvc-attribute.3", message, node);
            }
            Ok(parsed) => {
                self.progress.out.attribute(name.clone(), &parsed.text)?;
                let handle = self.progress.out.last_node();
                let ty = self.type_for(xdm, xdm, &text, &parsed, &context)?;
                self.progress.out.annotate(handle, &ty, false);
                let values = parsed.values;
                let fixed = [value, declared].into_iter().flatten().find(|v| v.fixed && !v.equals(&values));
                if let Some(v) = fixed {
                    let message = format!("the attribute {} must have the value '{}'", name.readable(), v.text);
                    self.report("cvc-au", message, node);
                }
                self.record_values(&values, handle, Some(owner), node);
                self.progress.out.attribute_values(values);
            }
        }
        Ok(inheritable)
    }

    /// The type for a node with the simple type `simple`, or with `whole`, whose content has that one. It is another
    /// one if the normalized text of the value is not enough to find the value again.
    fn type_for(
        &mut self,
        whole: &Arc<SchemaType>,
        simple: &Arc<SchemaType>,
        text: &str,
        parsed: &ParsedText,
        context: &ValueContext<'_>,
    ) -> Result<Arc<SchemaType>> {
        let Some(member) = &parsed.member else { return Ok(Arc::clone(whole)) };
        if simple.accepts_again(text, parsed, context)? {
            return Ok(Arc::clone(whole));
        }
        let key = (Arc::as_ptr(whole) as usize, Arc::as_ptr(member) as usize);
        let narrowed = self.progress.narrowed.entry(key).or_insert_with(|| Arc::new(whole.for_member(member)));
        Ok(Arc::clone(narrowed))
    }

    fn note_id(&mut self, id: String, owner: Option<O::Handle>, node: &Node) {
        let entry = self.progress.ids.owners.entry(id).or_insert_with(|| (owner, false, O::place(node)));
        if owner.is_some() && entry.0 != owner {
            if entry.0.is_none() {
                entry.0 = owner;
            } else if !entry.1 {
                entry.1 = true;
                entry.2 = O::place(node);
            }
        }
    }

    /// Notes ID, IDREF and ENTITY values.
    fn record_values(&mut self, values: &[AtomicValue], handle: O::Handle, owner: Option<O::Handle>, node: &Node) {
        let mut references = false;
        for value in values {
            let ty = value.atomic_type();
            if ty.derives_from(AtomicType::Id) {
                let id = value.string_value();
                if values.len() == 1 {
                    self.progress.out.mark_id(handle, owner.unwrap_or(handle), &id);
                }
                self.note_id(id, owner, node);
            } else if ty.derives_from(AtomicType::IdRef) {
                references = true;
                let id = value.string_value();
                if !self.progress.ids.owners.contains_key(&id) {
                    self.progress.ids.references.push((id, O::place(node)));
                }
            } else if ty.derives_from(AtomicType::Entity) && !(self.is_entity)(&value.string_value()) {
                let message = format!("'{}' is not the name of an unparsed entity", value.string_value());
                self.report("cvc-simple-type.3", message, node);
            }
        }
        if references {
            self.progress.out.mark_idrefs(handle);
        }
    }

    pub fn close(&mut self, frame: Frame<O::Handle>, parent: Option<O::Handle>) -> Result<()> {
        let schema = self.schema;
        let Frame {
            source: node,
            handle,
            ty,
            declaration,
            expect,
            text,
            has_text,
            has_elements,
            added,
            divided,
            default: renamed,
            ..
        } = frame;
        let constraint = declaration.and_then(|d| schema.element(d).value.as_ref());
        let whole = &schema.type_def(ty).xdm;
        let is_empty = !has_elements && !has_text;
        let mut content: Option<Vec<AtomicValue>> = None;
        match expect {
            Expect::Anything | Expect::Nil => {}
            Expect::Nothing => {
                if constraint.is_some() {
                    let message = "the type given by xsi:type has no content, so no default value";
                    self.report("cvc-elt.5.1.1", message, &node);
                }
            }
            Expect::Text(ty) => {
                let default = constraint.filter(|_| is_empty);
                let resolve = |p: Option<&str>| match default {
                    Some(_) => resolve_default(&node, &added, p, self.budget),
                    None => resolve_prefix(&node, p, self.budget),
                };
                let context = ValueContext::new(&resolve, self.budget);
                // Another type than the declared one gets the normalized text.
                let is_declared =
                    declaration.is_some_and(|d| Arc::ptr_eq(&schema.type_def(schema.element(d).ty).xdm, whole));
                let source = |d: &ValueConstraint| d.source.clone().filter(|_| is_declared).unwrap_or(d.text.clone());
                let text = default.map_or(text, |d| renamed.unwrap_or_else(|| source(d)));
                match ty.parse_whole(&text, &context) {
                    Err(e) => {
                        let message = format!("the content is not valid: {}", message_of(e)?);
                        if default.is_some_and(|d| is_valid_in_schema(&ty, d, self.budget)) {
                            let name = node.name().cloned().unwrap_or_else(|| QName::local("element"));
                            return Err(unresolvable_default(&name));
                        }
                        self.report("cvc-datatype-valid", message, &node);
                    }
                    Ok(parsed) => {
                        let narrowed = self.type_for(whole, &ty, &text, &parsed, &context)?;
                        if !Arc::ptr_eq(&narrowed, whole) {
                            self.progress.out.annotate(handle, &narrowed, false);
                        }
                        let ParsedText { values, text: normalized, .. } = parsed;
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
                        // Empty elements get the fixed value, which only has to be valid (clause 5.1).
                        if let Some(v) = constraint.filter(|v| v.fixed && default.is_none() && !equals(v)) {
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
                            if default.is_none() && normalized == text {
                                // Without nodes between it, this is one node.
                                let parts = node.children().filter(|c| c.kind() == NodeKind::Text);
                                parts.for_each(|part| self.progress.out.copy_text(&part));
                            } else {
                                self.progress.out.text(&normalized);
                            }
                        }
                        self.record_values(&values, handle, parent, &node);
                        content = Some(values);
                    }
                }
            }
            Expect::Elements { mixed, state } => {
                let model = schema.type_def(ty).complex().and_then(|c| c.model.as_ref());
                if let (Some(state), Some(model)) = (&state, model) {
                    if !model.accepts(state) {
                        let expected = model.expected(schema, state).join(", ");
                        let message = match expected.is_empty() {
                            true => "the content is incomplete, and no element can complete it".to_owned(),
                            false => format!("the content is incomplete; expected: {expected}"),
                        };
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
                        self.progress.out.text(&v.text);
                    } else {
                        let message = "the default value does not fit the type of the element";
                        self.report("cvc-elt.5.1.1", message, &node);
                    }
                }
            }
        }
        let found = self.progress.out.end_element(schema, &node, content.as_deref(), self.budget)?;
        for Violation { rule, message, path, line } in found {
            self.add(rule, message, |_| (path, line));
        }
        if self.progress.broken.contains(&node) {
            self.progress.damage.elements.push(handle);
            self.progress.broken.extend(node.parent());
        }
        Ok(())
    }

    /// Validation Root Valid (ID/IDREF), §3.3.4.5.
    pub fn check_ids(&mut self) {
        let IdTable { owners, references } = std::mem::take(&mut self.progress.ids);
        let mut problems: Vec<(O::Place, &'static str, String)> = Vec::new();
        for (id, (owner, duplicate, place)) in &owners {
            if owner.is_none() {
                problems.push((place.clone(), "cvc-id.1", format!("the ID '{id}' has no element to identify")));
            } else if *duplicate {
                problems.push((place.clone(), "cvc-id.2", format!("the ID '{id}' is used more than once")));
            }
        }
        for (id, place) in references {
            if !owners.contains_key(&id) {
                problems.push((place, "cvc-id.1", format!("there is no element with the ID '{id}'")));
            }
        }
        problems.sort();
        for (place, rule, message) in problems {
            self.add(rule, message, |paths| (O::path(&place, paths), O::line(&place)));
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
pub(crate) struct PostCheck<'a> {
    pub schema: &'a Components,
    pub typed: &'a Document,
    pub violations: &'a mut Vec<Violation>,
    pub options: &'a ValidationOptions,
    pub budget: &'a WorkBudget,
    /// Elements that contain violations found before.
    pub damaged: HashSet<Node>,
    pub paths: Paths,
}

impl PostCheck<'_> {
    fn report(&mut self, rule: &'static str, message: String, node: &Node) {
        if self.violations.len() < self.options.max_violations.max(1) {
            self.violations.push(Violation { rule, message, path: self.paths.of(node), line: line_of(node) });
        }
    }

    /// Goes through the copy with a [`Checker`].
    fn identity_constraints(
        &mut self,
        elements: &[(NodeHandle, ElementId)],
        nillable: &[NodeHandle],
        unassessed: bool,
    ) -> Result<()> {
        let typed = self.typed;
        let declarations: HashMap<Node, ElementId> =
            elements.iter().filter_map(|(h, id)| Some((typed.node(*h)?, *id))).collect();
        if declarations.is_empty() {
            return Ok(());
        }
        let nillable: HashSet<Node> = nillable.iter().filter_map(|h| typed.node(*h)).collect();
        let mut checker: Checker<Node> = Checker::new(self.schema, unassessed);
        let mut open: Vec<(Node, AxisIter)> = Vec::new();
        let mut next = typed.root().children().find(|n| n.kind() == NodeKind::Element);
        loop {
            if let Some(node) = next.take() {
                let start = checker::Start {
                    declaration: declarations.get(&node).copied(),
                    name: &decl_name(&node),
                    place: &|| node.clone(),
                    skipped: is_skipped(&node),
                    simple: node.type_annotation().is_some_and(|t| t.text_type().is_some()),
                    nilled: node.is_nilled(),
                    nillable: nillable.contains(&node),
                    damaged: self.damaged.contains(&node),
                    attributes: &|test| {
                        let attributes = node.attributes().filter(|a| a.name().is_some_and(test) && !is_skipped(a));
                        attributes.map(|a| Ok(values_key(&a.typed_value_within(self.budget)?))).collect()
                    },
                };
                checker.start(self.schema, &start, self.budget)?;
                let children = node.children();
                open.push((node, children));
            }
            let Some((node, children)) = open.last_mut() else { return Ok(()) };
            self.budget.spend(1)?;
            match children.next() {
                Some(child) if child.kind() == NodeKind::Element => next = Some(child),
                Some(_) => {}
                None => {
                    let mut key = || Ok(values_key(&node.typed_value_within(self.budget)?));
                    for Problem { rule, message, place } in checker.end(self.schema, &mut key, self.budget)? {
                        self.report(rule, message, &place);
                    }
                    open.pop();
                }
            }
        }
    }

    /// Assertion Satisfied (§3.13.4.1).
    pub fn assertions(&mut self, elements: &[(NodeHandle, TypeId, Node)]) -> Result<()> {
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

/// The type `xs:anyType` of elements that were not validated, as another object than that of the others.
fn skipped_type() -> &'static Arc<SchemaType> {
    static TYPE: OnceLock<Arc<SchemaType>> = OnceLock::new();
    TYPE.get_or_init(|| {
        let SchemaType { name, base, variety, restricted_union, simple, owner, asserted } = &*SchemaType::any_type();
        Arc::new(SchemaType {
            name: name.clone(),
            base: base.clone(),
            variety: variety.clone(),
            restricted_union: *restricted_union,
            simple: simple.clone(),
            owner: owner.clone(),
            asserted: *asserted,
        })
    })
}

/// Whether a node of the typed copy was not validated.
fn is_skipped(node: &Node) -> bool {
    node.type_annotation().is_none_or(|t| {
        Arc::ptr_eq(&t, skipped_type())
            || t.name.as_ref().is_some_and(|n| {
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
    if let Some(base) = element.outer_base_uri_within(budget)? {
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
