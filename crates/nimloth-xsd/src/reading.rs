//! Validation of documents while they are read (XSLT 3.0 §2.12, ADR 0031).
//!
//! [`Validating`] takes the parts of a document from a [`NodeSource`], and is
//! itself one that gives them with their types. An element is passed on when its
//! start was valid. If it has nothing but text, it is passed on when all of it was valid,
//! because its value may have to be normalized.
//!
//! Elements whose type has assertions are also collected in a tree for these. Of
//! all other elements nothing stays but IDs, references to them that had no
//! target yet, and the key sequences of identity constraints.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use nimloth_xdm::node::construct::XSLT;
use nimloth_xdm::node::{NodeKind, Outline};
use nimloth_xdm::{
    AtomicValue, AttributeType, CancellationToken, DocumentBuilder, Error, Node, NodeEvent, NodeHandle, NodeSource,
    QName, Result, Resume, SchemaType, StartEvent, Typing, UnparsedEntity, WorkBudget, namespaces,
};

use crate::facets::values_key;
use crate::identity::checker::{self, Checker, Problem};
use crate::model::{Components, TypeId};
use crate::nodes::{NodeValidation, ValidationCodes};
use crate::validate::{
    Binding, Frame, Output, Paths, PostCheck, Progress, Started, Validator, Violation, has_assertions, path_of,
};
use crate::{Schema, ValidationOptions};

/// A document that is validated while it is read.
pub struct Validating {
    source: Box<dyn NodeSource>,
    setup: Arc<Setup>,
    budget: WorkBudget,
    state: State,
}

/// What does not change.
struct Setup {
    components: Arc<Components>,
    options: ValidationOptions,
    codes: ValidationCodes,
    /// Whether an undeclared document element is valid if it names its type.
    strict: bool,
    /// Whether types are not wanted at all.
    untyped: bool,
    /// Whether violations are collected instead of being an error.
    collects: bool,
    outline: Outline,
    /// The limit of the steps, and how to cancel.
    steps: u64,
    cancellation: Option<CancellationToken>,
}

/// What was found so far.
#[derive(Clone)]
struct State {
    progress: Progress<Parts>,
    /// The document node, and the open elements.
    root: Node,
    open: Vec<Frame<Handle>>,
    /// What was read after the last element that started.
    peeked: Option<NodeEvent>,
    entities: Option<Arc<HashSet<String>>>,
    ended: bool,
}

impl Schema {
    /// Validates the document of `source` while it is read, with the result of
    /// [`Schema::validate_node`] in XSLT for its document node. `steps` limits the work
    /// in addition to that of `source`.
    ///
    /// The error for a document that is not valid takes the place of the part
    /// where that is found.
    ///
    /// # Errors
    ///
    /// Only for a document node that cannot be made.
    pub fn validate_source(
        &self,
        source: Box<dyn NodeSource>,
        document_uri: Option<&str>,
        how: &NodeValidation,
        codes: &ValidationCodes,
        budget: &WorkBudget,
    ) -> Result<Validating> {
        let (mut options, strict) = how.options(true);
        options.types_skipped = XSLT.types_skipped;
        let outline = Outline::new(document_uri, None);
        let root = outline.document()?;
        let setup = Setup {
            components: Arc::clone(&self.components),
            options,
            codes: *codes,
            strict,
            untyped: how.is_untyped(),
            collects: false,
            outline,
            steps: budget.remaining(),
            cancellation: budget.cancellation().cloned(),
        };
        Ok(Validating::new(source, setup, root))
    }

    /// Validates the document of `source` while it is read, and returns what is wrong with it. Only what is
    /// needed for IDs, identity constraints and assertions stays in memory.
    ///
    /// The result is that of [`Schema::assess`] with these differences: paths do not say which of several elements
    /// with the same name is meant, so that the reader should record line numbers; violations are in the order in
    /// which they are found; and identity constraints are only checked until there is another violation. After
    /// [`ValidationOptions::max_violations`] the rest of the document is not read.
    ///
    /// # Errors
    ///
    /// Those of `source`, such as that the document is not well-formed, and exceeded limits.
    pub fn assess_source(&self, source: Box<dyn NodeSource>, options: &ValidationOptions) -> Result<Vec<Violation>> {
        let outline = Outline::new(None, None);
        let root = outline.document()?;
        let setup = Setup {
            components: Arc::clone(&self.components),
            options: options.clone(),
            codes: ValidationCodes { invalid: "", undeclared: "", typed_root: true, document: "", ids: "" },
            strict: false,
            untyped: false,
            collects: true,
            outline,
            steps: options.max_steps,
            cancellation: options.cancellation.clone(),
        };
        let mut validating = Validating::new(source, setup, root);
        while !validating.state.ended && !validating.is_full() {
            validating.advance()?;
            // Nobody takes the typed copy.
            validating.state.progress.out.checked.clear();
        }
        Ok(validating.state.progress.violations)
    }
}

impl Validating {
    fn new(source: Box<dyn NodeSource>, setup: Setup, root: Node) -> Self {
        let checker = (!setup.components.constraints.is_empty()).then(|| Checker::new(&setup.components, false));
        let parts = Parts { checker: checker.map(Box::new), ..Parts::default() };
        let progress = Progress::new(parts);
        let state = State { progress, root, open: Vec::new(), peeked: None, entities: None, ended: false };
        Validating { source, budget: setup.budget(), setup: Arc::new(setup), state }
    }

    fn is_full(&self) -> bool {
        self.state.progress.violations.len() >= self.setup.options.max_violations.max(1)
    }

    /// Reads and validates the next part.
    fn advance(&mut self) -> Result<()> {
        let event = match self.state.peeked.take() {
            Some(event) => Some(event),
            None => self.source.next_event()?,
        };
        self.budget.spend(1)?;
        let source = &self.source;
        let entities = self.state.entities.get_or_insert_with(|| {
            let names = source.unparsed_entities().into_iter().map(|(name, _)| name);
            Arc::new(names.collect())
        });
        let is_entity = {
            let entities = Arc::clone(entities);
            move |name: &str| entities.contains(name)
        };
        let setup = Arc::clone(&self.setup);
        let mut v = Validator {
            schema: &setup.components,
            options: &setup.options,
            budget: &self.budget,
            is_entity: &is_entity,
            progress: &mut self.state.progress,
        };
        let open = &mut self.state.open;
        match event {
            Some(NodeEvent::Start(start)) => {
                let (leading, peeked) = read_leading(&mut *self.source)?;
                let goes_on = peeked.is_some();
                self.state.peeked = peeked;
                let above = open.last().map_or(&self.state.root, Frame::source);
                let node = setup.outline.element(above, *start, leading)?;
                if open.is_empty() {
                    setup.check_root(&node)?;
                }
                let binding = match open.last_mut() {
                    Some(parent) => v.child_binding(parent, &node)?,
                    None => Binding::Root,
                };
                let mut frame = v.open(&node, goes_on, binding, open.last())?;
                v.leading(&mut frame)?;
                if goes_on {
                    open.push(frame);
                } else {
                    v.close(frame, open.last().map(Frame::handle))?;
                }
            }
            Some(NodeEvent::End) => {
                if let Some(frame) = open.pop() {
                    v.close(frame, open.last().map(Frame::handle))?;
                }
            }
            Some(NodeEvent::Text(text)) => {
                if let Some(frame) = open.last_mut() {
                    v.child_text(frame, &text, None);
                }
            }
            Some(other) => v.progress.out.push(other),
            None => {
                if setup.options.check_ids {
                    v.check_ids();
                }
                self.state.ended = true;
            }
        }
        // Reports what looking up prefixes left to the next step.
        self.budget.spend(1)?;
        setup.check(&self.state.progress.violations)?;
        self.state.progress.out.flush();
        let Progress { out, broken, .. } = &mut self.state.progress;
        let violations = out.assert(&setup, broken, &self.budget)?;
        setup.check(&violations)?;
        for violation in violations {
            if !self.is_full() {
                self.state.progress.violations.push(violation);
            }
        }
        Ok(())
    }
}

/// What an element has before its first child element, and that. `None` if the
/// element ends without one.
fn read_leading(source: &mut dyn NodeSource) -> Result<(Vec<NodeEvent>, Option<NodeEvent>)> {
    let mut leading = Vec::new();
    loop {
        match source.next_event()? {
            None | Some(NodeEvent::End) => return Ok((leading, None)),
            Some(event @ NodeEvent::Start(_)) => return Ok((leading, Some(event))),
            Some(event) => leading.push(event),
        }
    }
}

impl Setup {
    fn budget(&self) -> WorkBudget {
        WorkBudget::new(self.steps).with_cancellation(self.cancellation.clone())
    }

    fn check(&self, violations: &[Violation]) -> Result<()> {
        let Some(violation) = violations.first().filter(|_| !self.collects) else { return Ok(()) };
        Err(Error::new(self.codes.of(violation), violation.to_string()))
    }

    /// The element of a document that is validated strictly has a declaration.
    fn check_root(&self, element: &Node) -> Result<()> {
        if self.strict { self.codes.check_declared(&self.components, Some(element)) } else { Ok(()) }
    }
}

impl NodeSource for Validating {
    fn next_event(&mut self) -> Result<Option<NodeEvent>> {
        if self.setup.untyped {
            return self.source.next_event();
        }
        loop {
            if let Some(event) = self.state.progress.out.checked.pop_front() {
                return Ok(Some(event));
            }
            if self.state.ended {
                return Ok(None);
            }
            self.advance()?;
        }
    }

    fn unparsed_entities(&self) -> Vec<(String, UnparsedEntity)> {
        self.source.unparsed_entities()
    }

    fn spent(&self) -> u64 {
        self.source.spent().saturating_add(self.budget.spent())
    }

    fn checkpoint(&self) -> Option<Box<dyn Resume>> {
        let source = self.source.checkpoint()?;
        Some(Box::new(ValidatingLater { source, setup: Arc::clone(&self.setup), state: self.state.clone() }))
    }

    fn can_resume(&self) -> bool {
        self.source.can_resume()
    }
}

/// The same from a place in the document.
struct ValidatingLater {
    source: Box<dyn Resume>,
    setup: Arc<Setup>,
    state: State,
}

impl Resume for ValidatingLater {
    fn resume(&self) -> Result<Box<dyn NodeSource>> {
        Ok(Box::new(Validating {
            source: self.source.resume()?,
            setup: Arc::clone(&self.setup),
            budget: self.setup.budget(),
            state: self.state.clone(),
        }))
    }
}

impl std::fmt::Debug for Validating {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Validating").field("depth", &self.state.open.len()).finish()
    }
}

/// An element or attribute that was passed on: the number of its event, and the
/// number of the attribute, from 1.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Handle(u64, usize);

/// A part of the typed copy, with the element whose type has assertions.
type Part = (NodeEvent, Option<(TypeId, Node)>);

/// The typed copy, as far as nobody took it.
#[derive(Clone, Default)]
struct Parts {
    /// What can still change, and how many parts were before it.
    pending: VecDeque<Part>,
    passed: u64,
    /// What was passed on since assertions were checked last.
    settled: VecDeque<Part>,
    checked: VecDeque<NodeEvent>,
    /// The text node at the end.
    text: String,
    /// The values of the attributes of the element that starts, without those
    /// that were not validated.
    values: Vec<(QName, Vec<AtomicValue>)>,
    checker: Option<Box<Checker<Spot>>>,
    /// The path of the last element that a constraint selected. Those in a row mostly have the same.
    path: Arc<str>,
    asserted: Option<Box<Asserted>>,
}

/// Where an element is, to report it when it has been passed.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Spot {
    line: Option<u32>,
    path: Arc<str>,
}

/// The longest path that is kept for each reference and key.
const LONG_PATH: usize = 400;

/// The names of the elements around `node` and its own.
fn short_path(node: &Node) -> String {
    let mut names = Vec::new();
    let mut length = 0;
    let mut current = Some(node.clone());
    while let Some(n) = current {
        if let (NodeKind::Element, Some(name)) = (n.kind(), n.name()) {
            let name = name.lexical();
            length += name.len() + 1;
            if length > LONG_PATH {
                // The last names say more than the first ones.
                names.push("...".to_owned());
                break;
            }
            names.push(name);
        }
        current = n.parent();
    }
    names.reverse();
    let start = if length > LONG_PATH { "" } else { "/" };
    format!("{start}{}", names.join("/"))
}

/// The outermost open element with assertions.
#[derive(Clone)]
struct Asserted {
    builder: DocumentBuilder,
    depth: usize,
    /// It and those in it.
    elements: Vec<(NodeHandle, TypeId, Node)>,
}

impl Parts {
    fn push(&mut self, event: NodeEvent) {
        self.end_text();
        self.pending.push_back((event, None));
    }

    fn end_text(&mut self) {
        if !self.text.is_empty() {
            self.pending.push_back((NodeEvent::Text(std::mem::take(&mut self.text)), None));
        }
    }

    /// Nothing that was added so far changes any more.
    fn flush(&mut self) {
        self.end_text();
        self.passed += self.pending.len() as u64;
        self.settled.append(&mut self.pending);
    }

    fn start_mut(&mut self, number: u64) -> Option<&mut StartEvent> {
        let index = usize::try_from(number.checked_sub(self.passed)?).ok()?;
        match self.pending.get_mut(index) {
            Some((NodeEvent::Start(start), _)) => Some(start),
            _ => None,
        }
    }

    /// Checks the assertions of elements that ended, and lets others take what
    /// was passed on. Elements that are broken are left out.
    fn assert(&mut self, setup: &Setup, broken: &HashSet<Node>, budget: &WorkBudget) -> Result<Vec<Violation>> {
        let mut violations = Vec::new();
        for (event, asserted) in std::mem::take(&mut self.settled) {
            let starts = matches!(event, NodeEvent::Start(_));
            let ends = matches!(event, NodeEvent::End);
            match (&mut self.asserted, asserted) {
                (None, None) => {}
                (None, Some((ty, node))) => {
                    let elements = Vec::new();
                    let mut builder = DocumentBuilder::new();
                    builder.parentless();
                    if let Some(base) = node.outer_base_uri_within(budget)? {
                        builder.set_base_uri(&base);
                    }
                    builder.event(with_scope(event.clone(), &node, budget)?)?;
                    let handle = builder.last_element();
                    let mut asserted = Box::new(Asserted { builder, depth: 1, elements });
                    asserted.elements.push((handle, ty, node));
                    self.asserted = Some(asserted);
                }
                (Some(tree), element) => {
                    tree.builder.event(event.clone())?;
                    tree.depth = tree.depth + usize::from(starts) - usize::from(ends);
                    if let Some((ty, node)) = element {
                        tree.elements.push((tree.builder.last_element(), ty, node));
                    }
                }
            }
            if ends && self.asserted.as_ref().is_some_and(|tree| tree.depth == 0) {
                if let Some(tree) = self.asserted.take() {
                    let typed = tree.builder.finish()?;
                    let mut post = PostCheck {
                        schema: &setup.components,
                        typed: &typed,
                        violations: &mut violations,
                        options: &setup.options,
                        budget,
                        damaged: HashSet::new(),
                        paths: Paths::default(),
                    };
                    let mut elements = tree.elements;
                    elements.retain(|(_, _, source)| !broken.contains(source));
                    post.assertions(&elements)?;
                }
            }
            self.checked.push_back(event);
        }
        Ok(violations)
    }
}

/// The start of an element that declares all namespaces in scope.
fn with_scope(event: NodeEvent, source: &Node, budget: &WorkBudget) -> Result<NodeEvent> {
    let NodeEvent::Start(mut start) = event else { return Ok(event) };
    let scope = source.in_scope_namespaces();
    budget.spend_items(scope.len())?;
    for (prefix, uri) in scope {
        if prefix.as_deref() != Some("xml") && !start.namespaces.iter().any(|(p, _)| *p == prefix) {
            start.namespaces.push((prefix, uri));
        }
    }
    Ok(NodeEvent::Start(start))
}

impl Output for Parts {
    type Handle = Handle;
    type Place = Spot;

    fn place(node: &Node) -> Spot {
        Spot { line: node.line(), path: Arc::from(short_path(node)) }
    }

    fn path(place: &Spot, _: &mut Paths) -> String {
        place.path.to_string()
    }

    fn line(place: &Spot) -> Option<u32> {
        place.line
    }

    /// The elements before the node may be gone by now.
    fn path_of(node: &Node, _: &mut Paths) -> String {
        path_of(node)
    }

    fn start_element(&mut self, name: QName, namespaces: &[(Option<&str>, &str)]) -> Result<()> {
        self.values.clear();
        self.push(NodeEvent::Start(Box::new(StartEvent {
            name,
            namespaces: namespaces.iter().map(|(p, u)| (p.map(str::to_owned), (*u).to_owned())).collect(),
            attributes: Vec::new(),
            entity_base: None,
            line: None,
            typed: None,
        })));
        Ok(())
    }

    fn attribute(&mut self, name: QName, value: &str) -> Result<()> {
        if let Some((NodeEvent::Start(start), _)) = self.pending.back_mut() {
            start.attributes.push((name, value.to_owned(), AttributeType::Untyped));
        }
        Ok(())
    }

    fn text(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn comment(&mut self, text: &str) -> Result<()> {
        self.push(NodeEvent::Comment(text.to_owned()));
        Ok(())
    }

    fn processing_instruction(&mut self, target: &str, data: &str) -> Result<()> {
        let (target, data) = (target.to_owned(), data.to_owned());
        self.push(NodeEvent::ProcessingInstruction { target, data, entity_base: None });
        Ok(())
    }

    fn last_node(&self) -> Handle {
        let attributes = match self.pending.back() {
            Some((NodeEvent::Start(start), _)) => start.attributes.len(),
            _ => 0,
        };
        Handle(self.passed + (self.pending.len() as u64).saturating_sub(1), attributes)
    }

    fn describe(&mut self, source: &Node) {
        let base = source.entity_base_uri().map(str::to_owned);
        match self.pending.back_mut() {
            Some((NodeEvent::Start(start), _)) => {
                start.entity_base = base;
                start.line = source.line();
            }
            Some((NodeEvent::ProcessingInstruction { entity_base, .. }, _)) => *entity_base = base,
            _ => {}
        }
    }

    fn annotate(&mut self, node: Handle, ty: &Arc<SchemaType>, nilled: bool) {
        let Some(start) = self.start_mut(node.0) else { return };
        let typed = start.typed.get_or_insert_with(Box::<Typing>::default);
        match node.1.checked_sub(1) {
            None => {
                typed.element = Some(Arc::clone(ty));
                typed.nilled = nilled;
            }
            Some(index) => {
                typed.attributes.resize(index + 1, None);
                typed.attributes[index] = Some(Arc::clone(ty));
            }
        }
    }

    fn mark_id(&mut self, node: Handle, _owner: Handle, _id: &str) {
        self.mark(node, true);
    }

    fn mark_idrefs(&mut self, node: Handle) {
        self.mark(node, false);
    }

    /// Keys may be missing from now on.
    fn damaged(&mut self) {
        self.checker = None;
    }

    fn attribute_values(&mut self, values: Vec<AtomicValue>) {
        if self.checker.is_none() {
            return;
        }
        if let Some((NodeEvent::Start(start), _)) = self.pending.back() {
            let ty = start.typed.as_ref().and_then(|t| t.attributes.last()).cloned().flatten();
            let is_typed =
                ty.is_some_and(|t| !t.name.as_ref().is_some_and(|n| n.is(Some(namespaces::XS), "untypedAtomic")));
            if let Some((name, ..)) = start.attributes.last().filter(|_| is_typed) {
                self.values.push((name.clone(), values));
            }
        }
    }

    fn started(&mut self, element: &Started<'_, Handle>, budget: &WorkBudget) -> Result<()> {
        let schema = element.schema;
        if let (Some(ty), Some(last)) = (element.ty, self.pending.back_mut()) {
            last.1 = has_assertions(schema, ty).then(|| (ty, element.source.clone()));
        }
        let (Some(checker), Some(name)) = (&mut self.checker, element.source.name()) else { return Ok(()) };
        let declaration = element.declaration.map(|id| (id, schema.element(id)));
        let ty = element.ty.map(|ty| &schema.type_def(ty).xdm);
        let values = &self.values;
        let (recent, spot) = (RefCell::new(&mut self.path), OnceCell::new());
        let start = checker::Start {
            declaration: declaration.filter(|(_, d)| !d.constraints.is_empty()).map(|(id, _)| id),
            name,
            // Several scopes can select the same element.
            place: &|| {
                let find = || {
                    let (path, mut recent) = (short_path(element.source), recent.borrow_mut());
                    if ***recent != *path {
                        **recent = Arc::from(path);
                    }
                    Spot { line: element.source.line(), path: Arc::clone(&recent) }
                };
                spot.get_or_init(find).clone()
            },
            skipped: ty.is_none_or(|t| t.name.as_ref().is_some_and(|n| n.is(Some(namespaces::XS), "untyped"))),
            simple: ty.is_some_and(|t| t.text_type().is_some()),
            nilled: element.nilled,
            nillable: declaration.is_some_and(|(_, d)| d.nillable),
            damaged: false,
            attributes: &|test| {
                let found = values.iter().filter(|(name, _)| test(name));
                Ok(found.map(|(_, values)| values_key(values)).collect())
            },
        };
        checker.start(schema, &start, budget)
    }

    fn end_element(
        &mut self,
        schema: &Components,
        source: &Node,
        values: Option<&[AtomicValue]>,
        budget: &WorkBudget,
    ) -> Result<Vec<Violation>> {
        self.push(NodeEvent::End);
        let Some(checker) = &mut self.checker else { return Ok(Vec::new()) };
        let problems = checker.end(schema, &mut || Ok(values_key(values.unwrap_or_default())), budget)?;
        let violation = |Problem { rule, message, place }: Problem<Spot>| {
            // Of an element that is still open, more is known.
            let here = place.line == source.line() && *place.path == *short_path(source);
            let path = if here { path_of(source) } else { place.path.to_string() };
            Violation { rule, message, path, line: place.line }
        };
        Ok(problems.into_iter().map(violation).collect())
    }
}

impl Parts {
    fn mark(&mut self, node: Handle, is_id: bool) {
        let Some(start) = self.start_mut(node.0) else { return };
        let ty = if is_id { AttributeType::Id } else { AttributeType::Idrefs };
        match node.1.checked_sub(1) {
            Some(index) => {
                if let Some(attribute) = start.attributes.get_mut(index) {
                    attribute.2 = ty;
                }
            }
            None => start.typed.get_or_insert_with(Box::<Typing>::default).content = ty,
        }
    }
}
