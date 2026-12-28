//! Documents that are read piece by piece (ADR 0031).
//!
//! Every node of a document that is being read is the top of a small tree of
//! its own: the node with its attributes, and a link to its parent. All such
//! trees have numbers in the order of the document, so that identity and order
//! of nodes are what they are in a document in memory.
//!
//! The content of an element is read when something asks for it. There are two
//! ways: with [`Children`] the children come one after the other, and nothing
//! stays of them that nobody holds. Every other access, such as an axis or the
//! string value, reads all of the content into memory, where it stays as long as
//! the node does. The first way can be used once only; what asks for the content
//! again afterwards gets an error, never a part of it.
//!
//! Where several branches need the same content, [`StreamHandle::mark`] says so,
//! and the reader goes back for each of them (see `tape.rs`). Every node has the
//! same identity each time: the parts are numbered as the nodes of one tree.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use super::axes::{Axis, AxisIter};
use super::document::{Document, DocumentData, STREAMED_NODES, WeakDocument, next_streamed_id};
use super::tape::{Place, Tapes};
use super::{AttributeType, DocumentBuilder, Node, NodeKind, UnparsedEntity};
use crate::error::{Error, Result};
use crate::qname::QName;
use crate::schema::SchemaType;

/// The start of an element that is read.
#[derive(Clone, Debug)]
pub struct StartEvent {
    /// The name of the element.
    pub name: QName,
    /// The namespace declarations: prefixes and URIs (see
    /// [`DocumentBuilder::start_element`]).
    pub namespaces: Vec<(Option<String>, String)>,
    /// The attributes.
    pub attributes: Vec<(QName, String, AttributeType)>,
    /// The URI of the external entity that the element is at the top of.
    pub entity_base: Option<String>,
    /// The line of the element, if lines are recorded.
    pub line: Option<u32>,
    /// What validation found out.
    pub typed: Option<Box<Typing>>,
}

/// The types of an element and its attributes.
#[derive(Clone, Debug, Default)]
pub struct Typing {
    /// The type of the element, if it was validated.
    pub element: Option<Arc<SchemaType>>,
    /// Those of its attributes, in their order. The last ones can be missing.
    pub attributes: Vec<Option<Arc<SchemaType>>>,
    /// Whether the element is nilled.
    pub nilled: bool,
    /// Whether the content of the element is an ID, or refers to some.
    pub content: AttributeType,
}

/// What a [`NodeSource`] reads, in document order.
#[derive(Clone, Debug)]
pub enum NodeEvent {
    /// The start of an element.
    Start(Box<StartEvent>),
    /// The end of the innermost element that is open.
    End,
    /// A whole text node, which is not empty.
    Text(String),
    /// A comment.
    Comment(String),
    /// A processing instruction.
    ProcessingInstruction {
        /// Its target.
        target: String,
        /// Its data.
        data: String,
        /// The URI of the external entity that it is at the top of.
        entity_base: Option<String>,
    },
}

/// Something that reads a document from its start to its end.
pub trait NodeSource: Send {
    /// The next part of the document; `None` at its end.
    ///
    /// # Errors
    ///
    /// The document is malformed or cannot be read, or a limit is exceeded.
    fn next_event(&mut self) -> Result<Option<NodeEvent>>;

    /// The unparsed entities that the DTD declares, which are known after the
    /// first event.
    fn unparsed_entities(&self) -> Vec<(String, UnparsedEntity)> {
        Vec::new()
    }

    /// The steps that reading took so far (see [`crate::WorkBudget`]).
    fn spent(&self) -> u64 {
        0
    }

    /// The place after the last event, to read the rest again from there.
    /// `None` if that is not possible.
    fn checkpoint(&self) -> Option<Box<dyn Resume>> {
        None
    }

    /// Whether there will be [checkpoints](NodeSource::checkpoint).
    fn can_resume(&self) -> bool {
        false
    }
}

/// A place in a document that can be read again from there.
pub trait Resume: Send {
    /// Starts reading at the place. The steps are counted from 0.
    ///
    /// # Errors
    ///
    /// The document cannot be read any more, or it is another one now.
    fn resume(&self) -> Result<Box<dyn NodeSource>>;
}

/// What a tree has that is a part of a document being read.
pub(crate) struct Part {
    /// The parent of the node at the top.
    pub above: Option<Node>,
    /// `None` for an [`Outline`].
    reader: Option<Arc<Reader>>,
    /// Whether the content of the top is not in this tree.
    open: bool,
    /// For an open tree: the same tree with its content, once it was read.
    rest: OnceLock<Document>,
    /// The namespaces in scope that ancestors declare.
    scope: OnceLock<Vec<Inherited>>,
}

/// A namespace that an ancestor outside of the tree declares.
pub(crate) struct Inherited {
    pub prefix: Option<Arc<str>>,
    /// The name of its namespace node.
    pub name: Option<QName>,
    pub uri: Arc<str>,
}

impl Part {
    /// The tree with the content of its top. That is the tree itself unless
    /// the content is still to be read.
    pub fn rest(&self, top: &Node) -> Option<&Document> {
        let reader = self.reader.as_ref().filter(|_| self.open)?;
        Some(self.rest.get_or_init(|| reader.read_content(top)))
    }

    /// Records that an expression went where a reader cannot go.
    pub fn out_of_reach(&self, axis: Axis) {
        let message = format!("the axis {} leaves what is in memory of a streamed document", axis.name());
        if let Some(reader) = &self.reader {
            reader.fail(Error::unsupported(message));
        }
    }

    /// The namespaces that the ancestors outside of the tree declare, without
    /// those that are hidden by others of them.
    pub fn scope(&self) -> &[Inherited] {
        self.scope.get_or_init(|| {
            let mut seen: std::collections::HashSet<Option<Arc<str>>> = std::collections::HashSet::new();
            let mut scope = Vec::new();
            let mut above = self.above.as_ref();
            while let Some(node) = above {
                let data = &node.document().data;
                let element = data.nodes.get(node.id() as usize).filter(|n| n.kind == NodeKind::Element);
                let (start, count) = element.map_or((0, 0), |n| (n.ns_start as usize, n.ns_count as usize));
                for (prefix, uri) in data.namespaces.iter().skip(start).take(count) {
                    if seen.insert(prefix.clone()) && !uri.is_empty() {
                        let name = prefix.as_deref().map(QName::local);
                        scope.push(Inherited { prefix: prefix.clone(), name, uri: Arc::clone(uri) });
                    }
                }
                // Every open node is the top of its tree.
                above = data.part.as_ref().and_then(|p| p.above.as_ref());
            }
            scope
        })
    }
}

/// How much was read of a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Progress {
    /// Nothing of its content.
    Fresh,
    /// Some of its children, one after the other.
    Reading,
    /// All of it.
    Ended,
}

/// A node whose end was not passed.
struct Open {
    node: Node,
    progress: Progress,
    /// Whether it has children, once that is known.
    has_children: Option<bool>,
    /// Where to go back to if somebody wants the content again, and whether
    /// that is the last time.
    again: Option<(Mark, bool)>,
}

impl Open {
    fn new(node: Node, progress: Progress) -> Self {
        Self { node, progress, has_children: None, again: None }
    }
}

/// A place before the content of a node.
#[derive(Clone, Copy)]
struct Mark {
    /// The identity of the mark.
    id: u64,
    place: Place,
    /// How many nodes there are before it.
    nodes: u64,
}

struct Inner {
    tapes: Tapes,
    /// How many nodes were read, and how many before the last event.
    nodes: u64,
    before: u64,
    open: Vec<Open>,
    /// The first error, and whether there is one.
    error: Option<Error>,
    failed: Arc<AtomicBool>,
    /// The marks that somebody has, and the number of the next one.
    marks: Vec<u64>,
    next_mark: u64,
    /// The node whose content is read again, until somebody asks.
    rewound: Option<Node>,
}

/// Where a document is read from, with the nodes that are open.
pub(crate) struct Reader {
    inner: Mutex<Inner>,
    /// Whether there is an error.
    failed: Arc<AtomicBool>,
    /// Whether every node counts, also those that nobody looks at.
    watched: AtomicBool,
    /// How many elements and documents were read into memory.
    kept: AtomicU64,
    /// The identity of the part with the document node. Those of others follow.
    first: u64,
    document_uri: Option<Arc<str>>,
    base_uri: Option<Arc<str>>,
}

/// What happened when the reader went on.
enum Step {
    /// The next child.
    Child(Node),
    /// A node that nobody asked for starts, or a node ends.
    Passed(Node, bool),
    /// There are no more children.
    End,
}

/// Receives every node when it starts, and again with `true` when it was
/// passed. If the content of a node that was passed is in memory, its
/// descendants are not reported on their own.
pub type Watch<'a> = dyn FnMut(&Node, bool) -> Result<()> + 'a;

impl Reader {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fail(&self, error: Error) {
        self.lock().fail(&error);
    }

    fn check(&self) -> Result<()> {
        if !self.failed.load(Ordering::Relaxed) {
            return Ok(());
        }
        match &self.lock().error {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }

    /// The tree for a node that was read, without content. `number` is the
    /// number of nodes before it.
    fn part(self: &Arc<Self>, parent: &Node, event: NodeEvent, number: u64) -> Result<Node> {
        let mut builder = DocumentBuilder::new();
        let open = matches!(event, NodeEvent::Start(_));
        add(&mut builder, event)?;
        if open {
            builder.end_element()?;
        }
        builder.parentless();
        Ok(self.place(builder.finish_data()?, Some(parent.clone()), open, self.first + number).root_of_part())
    }

    /// A tree as a part of the document.
    fn place(self: &Arc<Self>, mut data: DocumentData, above: Option<Node>, open: bool, id: u64) -> Document {
        data.id = id;
        data.document_uri.clone_from(&self.document_uri);
        data.base_uri.clone_from(&self.base_uri);
        let (rest, scope) = (OnceLock::new(), OnceLock::new());
        data.part = Some(Box::new(Part { above, reader: Some(Arc::clone(self)), open, rest, scope }));
        Document::from_data(data)
    }

    /// The tree of an open node with its content, which is read now. After an
    /// error it has none.
    fn read_content(self: &Arc<Self>, top: &Node) -> Document {
        let document = top.document();
        let above = document.data.part.as_ref().and_then(|p| p.above.clone());
        let mut inner = self.lock();
        let read = self.read_rest(&mut inner, top);
        if let Err(error) = &read {
            inner.fail(error);
        }
        let data = read.or_else(|_| {
            let mut builder = DocumentBuilder::resume(&document.data);
            if top.kind() == NodeKind::Element {
                builder.end_element()?;
            }
            builder.finish_data()
        });
        // Without content there is nothing that can fail.
        let data = data.unwrap_or_else(|_| DocumentBuilder::new().into_data());
        self.place(data, above, false, document.data.id)
    }

    fn read_rest(self: &Arc<Self>, inner: &mut Inner, top: &Node) -> Result<DocumentData> {
        self.enter_content(inner, top)?;
        // It is the last one.
        if let Some(open) = inner.open.last_mut() {
            open.progress = Progress::Ended;
        }
        self.kept.fetch_add(1, Ordering::Relaxed);
        let mut builder = DocumentBuilder::resume(&top.document().data);
        let is_element = top.kind() == NodeKind::Element;
        let mut depth = usize::from(is_element);
        loop {
            match inner.next_event()? {
                None if is_element => return Err(Error::unsupported("the document ended within an element")),
                None => break,
                Some(NodeEvent::End) => {
                    builder.end_element()?;
                    depth = depth.saturating_sub(1);
                    if depth == 0 && is_element {
                        break;
                    }
                }
                Some(event) => {
                    depth += usize::from(matches!(event, NodeEvent::Start(_)));
                    add(&mut builder, event)?;
                }
            }
        }
        builder.finish_data()
    }

    /// The content of a node is wanted, which is possible once, or once for each
    /// of several branches.
    fn enter_content(self: &Arc<Self>, inner: &mut Inner, node: &Node) -> Result<()> {
        let place = inner.open.iter().rposition(|o| o.node == *node);
        if let Some((place, open)) = place.and_then(|i| Some((i, inner.open.get_mut(i)?))) {
            if open.progress == Progress::Fresh {
                open.progress = Progress::Reading;
                return Ok(());
            }
            if open.again.is_some() {
                self.rewind(inner, place)?;
                return self.enter_content(inner, node);
            }
        }
        Err(Error::unsupported("the content of a node of a streamed document was already read"))
    }

    /// Goes back to where the content of an open node starts.
    fn rewind(self: &Arc<Self>, inner: &mut Inner, place: usize) -> Result<()> {
        let Some((mark, last)) = inner.open.get_mut(place).and_then(|o| o.again.take()) else { return Ok(()) };
        while inner.open.len() > place + 1 {
            let unread = inner.open.last().filter(|o| o.progress == Progress::Fresh && o.node.holders() > 1);
            if let Some(node) = unread.map(|o| o.node.clone()) {
                self.complete(inner, &node)?;
            }
            inner.open.pop();
        }
        inner.tapes.rewind(mark.place);
        inner.nodes = mark.nodes;
        if last {
            inner.release(mark);
        }
        if let Some(open) = inner.open.get_mut(place) {
            open.progress = Progress::Fresh;
            inner.rewound = Some(open.node.clone());
        }
        Ok(())
    }

    /// Marks the node whose content was not read, or will be read again.
    fn mark(self: &Arc<Self>) -> Result<Option<(Node, Mark)>> {
        self.check()?;
        let mut inner = self.lock();
        let inner = &mut *inner;
        let is_fresh = inner.open.last().is_some_and(|o| o.progress == Progress::Fresh);
        if !is_fresh {
            let Some(place) = inner.open.iter().rposition(|o| o.again.is_some()) else { return Ok(None) };
            self.rewind(inner, place)?;
        }
        let Some(node) = inner.open.last().map(|o| o.node.clone()) else { return Ok(None) };
        let id = inner.next_mark;
        inner.next_mark += 1;
        inner.marks.push(id);
        Ok(Some((node, Mark { id, place: inner.tapes.mark(), nodes: inner.nodes })))
    }

    /// Whether an open node has children, from the next event if its content was not read yet. That stays the next
    /// one. `None` if the node is not open any more.
    fn has_children(&self, node: &Node) -> Option<bool> {
        let mut inner = self.lock();
        let inner = &mut *inner;
        let place = inner.open.iter().rposition(|o| o.node == *node)?;
        let open = inner.open.get(place)?;
        let is_next = open.progress == Progress::Fresh && place + 1 == inner.open.len() && inner.error.is_none();
        if open.has_children.is_some() || !is_next {
            return open.has_children;
        }
        let mark = inner.tapes.mark();
        let event = inner.tapes.next_event();
        inner.tapes.rewind(mark);
        inner.tapes.release(mark);
        let any = match event {
            Ok(event) => !matches!(event, None | Some(NodeEvent::End)),
            Err(error) => {
                inner.fail(&error);
                false
            }
        };
        if let Some(open) = inner.open.get_mut(place) {
            open.has_children = Some(any);
        }
        Some(any)
    }

    /// The children of a node are wanted.
    fn start(self: &Arc<Self>, node: &Node) -> Result<()> {
        self.check()?;
        let mut inner = self.lock();
        self.enter_content(&mut inner, node).inspect_err(|error| {
            inner.fail(error);
        })
    }

    /// Goes to the next child of a node, or with `to_end` to its end.
    fn step(self: &Arc<Self>, node: &Node, to_end: bool) -> Result<Step> {
        self.check()?;
        let mut inner = self.lock();
        let inner = &mut *inner;
        let place = inner.open.iter().rposition(|o| o.node == *node);
        let place = place.ok_or_else(|| Error::unsupported("a node of a streamed document was already passed"))?;
        while inner.open.len() > place + 1 {
            if let Some(step) = self.leave(inner)? {
                return Ok(step);
            }
        }
        let Some(open) = inner.open.get_mut(place) else { return Ok(Step::End) };
        if open.progress == Progress::Ended {
            return Ok(Step::End);
        }
        open.progress = Progress::Reading;
        let watched = self.watched.load(Ordering::Relaxed);
        if to_end && !watched {
            let any = inner.skip()?;
            if let Some(open) = inner.open.get_mut(place) {
                open.progress = Progress::Ended;
                open.has_children.get_or_insert(any);
            }
            return Ok(Step::End);
        }
        let parent = open.node.clone();
        match inner.next_event()? {
            None | Some(NodeEvent::End) => {
                if let Some(open) = inner.open.get_mut(place) {
                    open.progress = Progress::Ended;
                    open.has_children.get_or_insert(false);
                }
                Ok(Step::End)
            }
            Some(event) => {
                let child = self.enter(inner, &parent, event)?;
                Ok(if to_end { Step::Passed(child, false) } else { Step::Child(child) })
            }
        }
    }

    /// The node for an event, which becomes the innermost one.
    fn enter(self: &Arc<Self>, inner: &mut Inner, parent: &Node, event: NodeEvent) -> Result<Node> {
        let is_element = matches!(event, NodeEvent::Start(_));
        if let Some(open) = inner.open.last_mut().filter(|o| o.node == *parent) {
            open.has_children = Some(true);
        }
        let node = self.part(parent, event, inner.before)?;
        if is_element || self.watched.load(Ordering::Relaxed) {
            let progress = if is_element { Progress::Fresh } else { Progress::Ended };
            inner.open.push(Open::new(node.clone(), progress));
        }
        Ok(node)
    }

    /// Reads the content of the innermost node into memory.
    fn complete(self: &Arc<Self>, inner: &mut Inner, node: &Node) -> Result<()> {
        let document = node.document();
        let data = self.read_rest(inner, node)?;
        let part = document.data.part.as_ref();
        let above = part.and_then(|p| p.above.clone());
        let rest = self.place(data, above, false, document.data.id);
        if let Some(part) = part {
            let _ = part.rest.set(rest);
        }
        Ok(())
    }

    /// Leaves the innermost node. `Some` is what has to be reported first.
    fn leave(self: &Arc<Self>, inner: &mut Inner) -> Result<Option<Step>> {
        let Some(open) = inner.open.last_mut() else { return Ok(None) };
        let watched = self.watched.load(Ordering::Relaxed);
        if open.progress == Progress::Fresh && open.node.holders() > 1 {
            // Somebody will need it.
            let node = open.node.clone();
            self.complete(inner, &node)?;
        } else if open.progress != Progress::Ended {
            if watched {
                open.progress = Progress::Reading;
                let parent = open.node.clone();
                match inner.next_event()? {
                    None | Some(NodeEvent::End) => {
                        if let Some(open) = inner.open.last_mut() {
                            open.progress = Progress::Ended;
                        }
                    }
                    Some(event) => {
                        let child = self.enter(inner, &parent, event)?;
                        return Ok(Some(Step::Passed(child, false)));
                    }
                }
            } else {
                inner.skip()?;
            }
        }
        let left = inner.open.pop();
        Ok(left.filter(|_| watched).map(|o| Step::Passed(o.node, true)))
    }
}

impl Inner {
    /// Remembers an error: nothing can be read after it.
    fn fail(&mut self, error: &Error) {
        self.error.get_or_insert_with(|| error.clone());
        self.failed.store(true, Ordering::Relaxed);
    }

    fn next_event(&mut self) -> Result<Option<NodeEvent>> {
        self.read_event().inspect_err(|error| self.fail(error))
    }

    fn read_event(&mut self) -> Result<Option<NodeEvent>> {
        let event = self.tapes.next_event()?;
        self.before = self.nodes;
        self.nodes += match &event {
            Some(NodeEvent::Start(start)) => 1 + start.attributes.len() as u64,
            Some(NodeEvent::End) | None => 0,
            Some(_) => 1,
        };
        if self.nodes >= STREAMED_NODES {
            return Err(Error::dynamic_limit("the streamed document has too many nodes"));
        }
        Ok(event)
    }

    fn release(&mut self, mark: Mark) {
        if let Some(place) = self.marks.iter().rposition(|id| *id == mark.id) {
            self.marks.remove(place);
            self.tapes.release(mark.place);
        }
    }

    /// Reads up to the end of the innermost node.
    /// Whether there was something before that.
    fn skip(&mut self) -> Result<bool> {
        let mut depth = 1_usize;
        let mut any = false;
        while depth > 0 {
            match self.next_event()? {
                None => return Ok(any),
                Some(NodeEvent::End) => depth -= 1,
                Some(NodeEvent::Start(_)) => depth += 1,
                Some(_) => {}
            }
            any |= depth > 0;
        }
        Ok(any)
    }
}

/// Adds what was read to a tree.
fn add(builder: &mut DocumentBuilder, event: NodeEvent) -> Result<()> {
    match event {
        NodeEvent::Start(start) => {
            let namespaces: Vec<_> = start.namespaces.iter().map(|(p, u)| (p.as_deref(), u.as_str())).collect();
            builder.start_element(start.name, &namespaces)?;
            let node = builder.last_node();
            if let Some(uri) = &start.entity_base {
                builder.set_node_base_uri(node, uri);
            }
            if let Some(line) = start.line {
                builder.set_line(node, line);
            }
            let typed = start.typed;
            for (index, (name, value, ty)) in start.attributes.into_iter().enumerate() {
                builder.typed_attribute(name, &value, ty)?;
                if let Some(Some(ty)) = typed.as_ref().and_then(|t| t.attributes.get(index)) {
                    builder.annotate(builder.last_node(), ty, false);
                }
            }
            if let Some(typed) = typed {
                if let Some(ty) = &typed.element {
                    builder.annotate(node, ty, typed.nilled);
                }
                builder.mark_content(typed.content);
            }
            Ok(())
        }
        NodeEvent::End => builder.end_element(),
        NodeEvent::Text(text) => {
            builder.owned_text(text);
            Ok(())
        }
        NodeEvent::Comment(text) => builder.comment(&text),
        NodeEvent::ProcessingInstruction { target, data, entity_base } => {
            builder.processing_instruction(&target, &data)?;
            if let Some(uri) = &entity_base {
                let node = builder.last_node();
                builder.set_node_base_uri(node, uri);
            }
            Ok(())
        }
    }
}

/// Makes nodes for those who look at a document while they read it. Each has a tree of its own
/// with nothing but the start of the element, some of its content, and a link to its
/// parent.
#[derive(Clone, Debug)]
pub struct Outline {
    document_uri: Option<Arc<str>>,
    base_uri: Option<Arc<str>>,
}

impl Outline {
    /// For the document with these URIs. The base URI is that of the document
    /// unless there is another one.
    pub fn new(document_uri: Option<&str>, base_uri: Option<&str>) -> Self {
        let document_uri: Option<Arc<str>> = document_uri.map(Arc::from);
        Self { base_uri: base_uri.map(Arc::from).or_else(|| document_uri.clone()), document_uri }
    }

    /// The document node.
    ///
    /// # Errors
    ///
    /// None.
    pub fn document(&self) -> Result<Node> {
        Ok(self.place(DocumentBuilder::new().finish_data()?, None))
    }

    /// An element in such a node, with content that has no elements.
    ///
    /// # Errors
    ///
    /// The events do not fit together.
    pub fn element(&self, parent: &Node, start: StartEvent, content: Vec<NodeEvent>) -> Result<Node> {
        let mut builder = DocumentBuilder::new();
        add(&mut builder, NodeEvent::Start(Box::new(start)))?;
        for event in content {
            add(&mut builder, event)?;
        }
        builder.end_element()?;
        builder.parentless();
        Ok(self.place(builder.finish_data()?, Some(parent.clone())))
    }

    fn place(&self, mut data: DocumentData, above: Option<Node>) -> Node {
        data.document_uri.clone_from(&self.document_uri);
        data.base_uri.clone_from(&self.base_uri);
        let (rest, scope) = (OnceLock::new(), OnceLock::new());
        data.part = Some(Box::new(Part { above, reader: None, open: false, rest, scope }));
        Document::from_data(data).root_of_part()
    }
}

impl DocumentBuilder {
    /// Adds what was read to the tree.
    ///
    /// # Errors
    ///
    /// The events do not fit together.
    pub fn event(&mut self, event: NodeEvent) -> Result<()> {
        add(self, event)
    }
}

/// A document that is being read. Its nodes can be used as long as it is
/// there.
pub struct StreamedDocument {
    reader: Arc<Reader>,
    root: Node,
}

impl StreamedDocument {
    /// Starts reading a document.
    ///
    /// # Errors
    ///
    /// The document cannot be read up to its first node.
    pub fn open(
        source: Box<dyn NodeSource>,
        document_uri: Option<&str>,
        base_uri: Option<&str>,
    ) -> Result<StreamedDocument> {
        let document_uri: Option<Arc<str>> = document_uri.map(Arc::from);
        let mut source = Box::new(Ahead { source, next: None, uri: document_uri.clone() });
        source.next = Some(source.next_event()?);
        let mut builder = DocumentBuilder::new();
        for (name, entity) in source.unparsed_entities() {
            builder.unparsed_entity(&name, entity);
        }
        let failed = Arc::new(AtomicBool::new(false));
        let reader = Arc::new(Reader {
            inner: Mutex::new(Inner {
                tapes: Tapes::new(source),
                // The document node.
                nodes: 1,
                before: 0,
                open: Vec::new(),
                error: None,
                failed: Arc::clone(&failed),
                marks: Vec::new(),
                next_mark: 0,
                rewound: None,
            }),
            first: next_streamed_id(),
            failed,
            watched: AtomicBool::new(false),
            kept: AtomicU64::new(0),
            base_uri: base_uri.map(Arc::from).or_else(|| document_uri.clone()),
            document_uri,
        });
        let root = reader.place(builder.finish_data()?, None, true, reader.first).root_of_part();
        reader.lock().open.push(Open::new(root.clone(), Progress::Fresh));
        Ok(Self { reader, root })
    }

    /// The document node.
    pub fn root(&self) -> &Node {
        &self.root
    }

    /// Reports every node to the [`Watch`] of those who read, also the ones
    /// that nobody asks for.
    pub fn watch_all(&self) {
        self.reader.watched.store(true, Ordering::Relaxed);
    }

    /// The error that occurred while content was read that something asked for.
    /// What was computed since is wrong then.
    ///
    /// # Errors
    ///
    /// That error, every time.
    pub fn check(&self) -> Result<()> {
        self.reader.check()
    }

    /// The steps that reading took so far.
    pub fn spent(&self) -> u64 {
        self.reader.lock().tapes.spent()
    }

    /// How much of the document is remembered where several branches need the same
    /// content, in bytes, before the source is read again for them.
    pub fn remember(&self, bytes: usize) {
        self.reader.lock().tapes.set_limit(bytes);
    }

    /// How often the source was read again.
    pub fn resumed(&self) -> u64 {
        self.reader.lock().tapes.resumed()
    }

    /// The node whose content is read again since the last call, if any.
    pub fn take_rewound(&self) -> Option<Node> {
        self.reader.lock().rewound.take()
    }

    /// The document for those who go through it several times.
    pub fn handle(&self) -> StreamHandle {
        StreamHandle(Arc::clone(&self.reader))
    }

    /// How many elements and documents were read into memory as a whole,
    /// without those in others.
    pub fn kept(&self) -> u64 {
        self.reader.kept.load(Ordering::Relaxed)
    }
}

impl Drop for StreamedDocument {
    fn drop(&mut self) {
        let mut inner = self.reader.lock();
        inner.tapes.close();
        inner.rewound = None;
        // The innermost first, so that they do not drop each other.
        while let Some(open) = inner.open.pop() {
            drop(open);
        }
    }
}

impl fmt::Debug for StreamedDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamedDocument").field("root", &self.root).field("kept", &self.kept()).finish()
    }
}

/// A document that is being read, for those who need its content more than once.
#[derive(Clone)]
pub struct StreamHandle(Arc<Reader>);

impl fmt::Debug for StreamHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StreamHandle")
    }
}

impl StreamHandle {
    /// Marks the node whose content comes next. `None` if it is already being
    /// read: nobody can need all of it then.
    ///
    /// # Errors
    ///
    /// Those of the document.
    pub fn mark(&self) -> Result<Option<Again>> {
        let marked = self.0.mark().inspect_err(|error| self.0.fail(error.clone()))?;
        Ok(marked.map(|(node, mark)| Again { reader: Arc::clone(&self.0), node, mark }))
    }

    /// Whether the content of a node is read from this document.
    pub fn reads(&self, node: &Node) -> bool {
        node.open_part().and_then(|p| p.reader.as_ref()).is_some_and(|r| Arc::ptr_eq(r, &self.0))
    }
}

/// A node whose content several branches can go through, one after the other.
pub struct Again {
    reader: Arc<Reader>,
    node: Node,
    mark: Mark,
}

impl Again {
    /// The node.
    pub fn node(&self) -> &Node {
        &self.node
    }

    /// Whether the document can be read again without all of it being remembered.
    pub fn can_resume(&self) -> bool {
        self.reader.lock().tapes.can_resume()
    }

    /// Another branch starts, the last one or not. What the one before read can be
    /// read again now. All nodes are still reported to `watch`.
    ///
    /// # Errors
    ///
    /// Those of the document, and those of `watch`.
    pub fn next_branch(&self, last: bool, watch: &mut Watch<'_>) -> Result<()> {
        let is_used = |inner: &Inner| {
            let open = inner.open.iter().rfind(|o| o.node == self.node);
            open.is_some_and(|o| o.progress != Progress::Fresh)
        };
        if self.reader.watched.load(Ordering::Relaxed) && is_used(&self.reader.lock()) {
            self.node.read_to_end(watch)?;
        }
        let mut inner = self.reader.lock();
        let used = is_used(&inner);
        if let Some(open) = inner.open.iter_mut().rfind(|o| o.node == self.node && used) {
            open.again = Some((self.mark, last));
        } else if last {
            inner.release(self.mark);
        }
        Ok(())
    }
}

impl Drop for Again {
    fn drop(&mut self) {
        let mut inner = self.reader.lock();
        if let Some(open) = inner.open.iter_mut().rfind(|o| o.node == self.node) {
            if open.again.as_ref().is_some_and(|(mark, _)| mark.id == self.mark.id) {
                open.again = None;
            }
        }
        inner.release(self.mark);
    }
}

impl fmt::Debug for Again {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Again").field("node", &self.node).finish()
    }
}

/// A source whose next event may already be known.
struct Ahead {
    source: Box<dyn NodeSource>,
    next: Option<Option<NodeEvent>>,
    /// Of the document, for errors.
    uri: Option<Arc<str>>,
}

impl NodeSource for Ahead {
    fn next_event(&mut self) -> Result<Option<NodeEvent>> {
        match self.next.take() {
            Some(known) => Ok(known),
            None => self.source.next_event().map_err(|error| match &self.uri {
                Some(uri) => error.in_document(uri),
                None => error,
            }),
        }
    }

    fn unparsed_entities(&self) -> Vec<(String, UnparsedEntity)> {
        self.source.unparsed_entities()
    }

    fn spent(&self) -> u64 {
        self.source.spent()
    }

    fn checkpoint(&self) -> Option<Box<dyn Resume>> {
        if self.next.is_some() { None } else { self.source.checkpoint() }
    }

    fn can_resume(&self) -> bool {
        self.source.can_resume()
    }
}

/// The children of a node, one after the other. Those of a node that is being
/// read are gone afterwards, unless somebody still has them when the next one
/// is wanted.
pub struct Children(Source);

impl std::fmt::Debug for Children {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Children").finish_non_exhaustive()
    }
}

enum Source {
    Tree(AxisIter),
    /// Whether reading has started is last.
    Reader(Arc<Reader>, Node, bool),
    Done,
}

impl Children {
    /// The next child.
    ///
    /// # Errors
    ///
    /// Those of the document, and those of `watch`.
    pub fn next(&mut self, watch: &mut Watch<'_>) -> Result<Option<Node>> {
        let (reader, parent) = match &mut self.0 {
            Source::Tree(nodes) => return Ok(nodes.next()),
            Source::Done => return Ok(None),
            Source::Reader(reader, parent, started) => {
                if !std::mem::replace(started, true) {
                    reader.start(parent)?;
                }
                (reader, parent)
            }
        };
        loop {
            match reader.step(parent, false)? {
                Step::Child(node) => {
                    if reader.watched.load(Ordering::Relaxed) {
                        watch(&node, false)?;
                    }
                    return Ok(Some(node));
                }
                Step::Passed(node, left) => watch(&node, left)?,
                Step::End => break,
            }
        }
        self.0 = Source::Done;
        Ok(None)
    }
}

impl Node {
    /// How many handles of nodes in the same tree there are, without those that are
    /// [detached](Node::detached) from this one.
    pub fn holders(&self) -> usize {
        self.document().data.holders()
    }

    /// A number for the node among those of its document, which is the same
    /// each time that a streamed document is read: an identity of the document, or
    /// of this node, and a place in there.
    pub fn lasting_identity(&self) -> (u64, u32) {
        let (tree, place, _) = self.identity();
        match &self.document().data.part {
            // The node at the top of other parts has the place 1.
            Some(part) => (tree + u64::from(place) - u64::from(part.above.is_some()), 0),
            None => (tree, place),
        }
    }

    /// Whether the content of this node is still to be read.
    pub fn is_unread(&self) -> bool {
        self.open_part().is_some_and(|p| p.rest.get().is_none())
    }

    /// Whether there is another handle of a node in the same tree.
    pub fn is_shared(&self) -> bool {
        self.holders() > 1
    }

    /// What tells whether somebody else has this node or a node of its content, which is another document
    /// if it was kept. Nothing if nobody has.
    pub fn others(&self) -> Vec<WeakDocument> {
        let kept = self.open_part().and_then(|part| part.rest.get());
        // The node has a handle of its own content.
        let documents = std::iter::once(self.document()).chain(kept);
        documents.filter(|document| document.data.holders() > 1).map(Document::downgrade).collect()
    }

    /// Whether the node is part of a document that is being read.
    pub fn is_streamed(&self) -> bool {
        self.document().data.part.is_some()
    }

    /// The node at the top of the part of a streamed document that has this
    /// node, or the root of another tree.
    pub fn top(&self) -> Node {
        self.document().root_of_part()
    }

    fn open_part(&self) -> Option<&Part> {
        let part = self.document().data.part.as_deref().filter(|p| p.open)?;
        (self.ns() == 0 && matches!(self.kind(), NodeKind::Document | NodeKind::Element)).then_some(part)
    }

    /// The same node in a tree that has its content, which is read now if
    /// necessary. `None` if this is such a tree.
    pub(crate) fn with_content(&self) -> Option<Node> {
        let rest = self.open_part()?.rest(self)?;
        Some(Node::new(rest.clone(), self.id()))
    }

    /// Whether this node has children, if its content is not in memory: that does not read it.
    pub(crate) fn has_children_to_read(&self) -> Option<bool> {
        let part = self.open_part().filter(|p| p.rest.get().is_none())?;
        part.reader.as_ref()?.has_children(self)
    }

    /// Reads the content of this node into memory, unless it is there.
    pub fn keep(&self) {
        let _ = self.with_content();
    }

    /// Like [`Node::keep`], if somebody else than the caller has the node.
    pub fn keep_if_shared(&self) {
        // The reader and the caller have it.
        if self.is_unread() && self.holders() > 2 {
            self.keep();
        }
    }

    /// Like [`Node::keep`], if there are more than `before` handles, and nothing
    /// of the content was read, or all of it can be read again.
    pub fn keep_for_others(&self, before: usize) {
        let reader = self.open_part().filter(|p| p.rest.get().is_none()).and_then(|p| p.reader.as_ref());
        let Some(reader) = reader.filter(|_| self.holders() > before) else { return };
        let is_there = |o: &Open| o.progress == Progress::Fresh || o.again.is_some();
        let is_there = reader.lock().open.iter().any(|o| o.node == *self && is_there(o));
        if is_there {
            self.keep();
        }
    }

    /// The children of this node, which are only read when they are wanted.
    pub fn read_children(&self) -> Children {
        match self.open_part() {
            Some(Part { reader: Some(reader), rest, .. }) if rest.get().is_none() => {
                Children(Source::Reader(Arc::clone(reader), self.clone(), false))
            }
            _ => Children(Source::Tree(self.children())),
        }
    }

    /// Reads up to the end of this node, without passing it.
    ///
    /// # Errors
    ///
    /// Those of the document, and those of `watch`.
    pub fn read_to_end(&self, watch: &mut Watch<'_>) -> Result<()> {
        let Some(part) = self.open_part().filter(|p| p.rest.get().is_none()) else { return Ok(()) };
        let Some(reader) = &part.reader else { return Ok(()) };
        loop {
            match reader.step(self, true)? {
                Step::Child(_) => {}
                Step::Passed(node, left) => watch(&node, left)?,
                Step::End => return Ok(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads a list of events.
    struct List(std::vec::IntoIter<NodeEvent>, u64);

    impl NodeSource for List {
        fn next_event(&mut self) -> Result<Option<NodeEvent>> {
            self.1 += 1;
            Ok(self.0.next())
        }

        fn spent(&self) -> u64 {
            self.1
        }
    }

    fn start(name: &str, attributes: &[(&str, &str)]) -> NodeEvent {
        let attribute = |(n, v): &(&str, &str)| (QName::local(n), (*v).to_owned(), AttributeType::Untyped);
        NodeEvent::Start(Box::new(StartEvent {
            name: QName::local(name),
            namespaces: vec![(Some(format!("p{name}")), format!("urn:{name}"))],
            attributes: attributes.iter().map(attribute).collect(),
            entity_base: None,
            line: None,
            typed: None,
        }))
    }

    /// `<a x="1"><b n="1">one</b><c><b n="2">two<d/></b></c>tail<!--end--></a>`
    fn sample() -> StreamedDocument {
        let text = |t: &str| NodeEvent::Text(t.to_owned());
        let events = vec![
            start("a", &[("x", "1")]),
            start("b", &[("n", "1")]),
            text("one"),
            NodeEvent::End,
            start("c", &[]),
            start("b", &[("n", "2")]),
            text("two"),
            start("d", &[]),
            NodeEvent::End,
            NodeEvent::End,
            NodeEvent::End,
            text("tail"),
            NodeEvent::Comment("end".to_owned()),
            NodeEvent::End,
        ];
        StreamedDocument::open(Box::new(List(events.into_iter(), 0)), Some("http://x/doc"), None).unwrap()
    }

    fn silent(_: &Node, _: bool) -> Result<()> {
        Ok(())
    }

    fn label(node: &Node) -> String {
        node.name().map_or_else(|| format!("#{}", node.kind().name()), |n| n.local_name().to_owned())
    }

    fn all(node: &Node) -> Vec<Node> {
        let mut children = node.read_children();
        let mut out = Vec::new();
        while let Some(child) = children.next(&mut silent).unwrap() {
            out.push(child);
        }
        out
    }

    #[test]
    fn children_one_by_one() {
        let document = sample();
        let mut top = document.root().read_children();
        let a = top.next(&mut silent).unwrap().unwrap();
        assert_eq!(a.attribute(None, "x").unwrap().string_value(), "1");
        assert_eq!(a.parent().as_ref(), Some(document.root()));
        assert_eq!(a.root(), *document.root());
        assert_eq!(a.base_uri().as_deref(), Some("http://x/doc"));
        let mut names = Vec::new();
        let mut children = a.read_children();
        while let Some(child) = children.next(&mut silent).unwrap() {
            assert!(a.is_ancestor_of(&child) && a < child);
            names.push(label(&child));
        }
        assert_eq!(names, ["b", "c", "#text", "#comment"]);
        assert!(top.next(&mut silent).unwrap().is_none());
        assert_eq!(document.kept(), 0);
        document.check().unwrap();
    }

    #[test]
    fn what_is_held_is_kept() {
        let document = sample();
        let a = all(document.root());
        assert_eq!(a.len(), 1);
        assert_eq!(document.kept(), 1);
        assert_eq!(a[0].string_value(), "onetwotail");

        let document = sample();
        let a = document.root().read_children().next(&mut silent).unwrap().unwrap();
        let children = all(&a);
        assert_eq!(document.kept(), 2);
        assert_eq!(children[0].string_value(), "one");
        let d = children[1].axis(Axis::Descendant).last().unwrap();
        let names: Vec<String> = d.axis(Axis::AncestorOrSelf).map(|n| label(&n)).collect();
        assert_eq!(names, ["d", "b", "c", "a", "#document-node"]);
        assert!(children.windows(2).all(|w| w[0] < w[1]));
        assert!(children[1].is_ancestor_of(&d) && a.is_ancestor_of(&d) && document.root().is_ancestor_of(&d));
        assert!(!children[0].is_ancestor_of(&d));
        assert_eq!(d.root(), *document.root());
        document.check().unwrap();
    }

    #[test]
    fn content_on_demand() {
        let document = sample();
        let a = document.root().read_children().next(&mut silent).unwrap().unwrap();
        let mut children = a.read_children();
        let b = children.next(&mut silent).unwrap().unwrap();
        assert!(b.is_unread());
        assert_eq!(b.string_value(), "one");
        assert!(!b.is_unread());
        let text = b.children().next().unwrap();
        assert_eq!(text.parent().unwrap(), b);
        assert_eq!(b.children().count(), 1);
        drop((b, text));
        assert_eq!(label(&children.next(&mut silent).unwrap().unwrap()), "c");
        document.check().unwrap();
    }

    #[test]
    fn namespaces_of_ancestors() {
        let document = sample();
        let a = document.root().read_children().next(&mut silent).unwrap().unwrap();
        let b = a.read_children().next(&mut silent).unwrap().unwrap();
        assert_eq!(b.lookup_namespace(Some("pa")).as_deref(), Some("urn:a"));
        let values = |node: &Node| -> Vec<(String, String)> {
            let mut out: Vec<_> = node.axis(Axis::Namespace).map(|n| (label(&n), n.string_value())).collect();
            out.sort();
            out
        };
        let before = values(&b);
        assert_eq!(before.len(), 3);
        assert_eq!(before[0], ("pa".to_owned(), "urn:a".to_owned()));
        let node = b.axis(Axis::Namespace).last().unwrap();
        b.keep();
        assert_eq!(values(&b), before);
        assert_eq!(b.axis(Axis::Namespace).last().unwrap(), node);
        assert_eq!(b.in_scope_namespaces().len(), 3);
    }

    #[test]
    fn never_a_part_of_the_content() {
        let document = sample();
        let a = document.root().read_children().next(&mut silent).unwrap().unwrap();
        let _ = a.read_children().next(&mut silent).unwrap().unwrap();
        assert_eq!(a.string_value(), "");
        assert_eq!(document.check().unwrap_err().code().local_name(), "NMLT0002");

        let document = sample();
        let a = document.root().read_children().next(&mut silent).unwrap().unwrap();
        let children = all(&a);
        assert_eq!(children[1].axis(Axis::PrecedingSibling).count(), 0);
        assert!(document.check().is_err());
    }

    #[test]
    fn watching() {
        let document = sample();
        document.watch_all();
        let mut seen = Vec::new();
        let mut watch = |node: &Node, left: bool| {
            seen.push(format!("{}{}", if left { "/" } else { "" }, label(node)));
            Ok(())
        };
        let a = document.root().read_children().next(&mut watch).unwrap().unwrap();
        let mut children = a.read_children();
        let b = children.next(&mut watch).unwrap().unwrap();
        b.keep();
        let c = children.next(&mut watch).unwrap().unwrap();
        c.read_to_end(&mut watch).unwrap();
        a.read_to_end(&mut watch).unwrap();
        let expected =
            ["a", "b", "/b", "c", "b", "#text", "/#text", "d", "/d", "/b", "/c", "#text", "/#text", "#comment"];
        assert_eq!(seen[..14], expected);
        assert_eq!(seen[14..], ["/#comment"]);
        assert!(document.spent() > 10);
    }
}
