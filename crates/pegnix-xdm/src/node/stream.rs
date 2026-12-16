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

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use super::axes::{Axis, AxisIter};
use super::document::{Document, DocumentData, next_document_id};
use super::{AttributeType, DocumentBuilder, Node, NodeKind, UnparsedEntity};
use crate::error::{Error, Result};
use crate::qname::QName;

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
}

/// What a tree has that is a part of a document being read.
pub(crate) struct Part {
    /// The parent of the node at the top.
    pub above: Option<Node>,
    reader: Arc<Reader>,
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
        self.open.then(|| self.rest.get_or_init(|| self.reader.read_content(top)))
    }

    /// Records that an expression went where a reader cannot go.
    pub fn out_of_reach(&self, axis: Axis) {
        let message = format!("the axis {} leaves what is in memory of a streamed document", axis.name());
        self.reader.fail(Error::unsupported(message));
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
}

struct Inner {
    source: Option<Box<dyn NodeSource>>,
    open: Vec<Open>,
    error: Option<Error>,
}

/// Where a document is read from, with the nodes that are open.
pub(crate) struct Reader {
    inner: Mutex<Inner>,
    /// Whether there is an error.
    failed: AtomicBool,
    /// Whether every node counts, also those that nobody looks at.
    watched: AtomicBool,
    /// How many elements and documents were read into memory.
    kept: AtomicU64,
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
        self.lock().error.get_or_insert(error);
        self.failed.store(true, Ordering::Relaxed);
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

    /// The tree for a node that was read, without content.
    fn part(self: &Arc<Self>, parent: &Node, event: NodeEvent) -> Result<Node> {
        let mut builder = DocumentBuilder::new();
        let open = matches!(event, NodeEvent::Start(_));
        add(&mut builder, event)?;
        if open {
            builder.end_element()?;
        }
        builder.parentless();
        Ok(self.place(builder.finish_data()?, Some(parent.clone()), open, None).root_of_part())
    }

    /// A tree as a part of the document.
    fn place(
        self: &Arc<Self>,
        mut data: DocumentData,
        above: Option<Node>,
        open: bool,
        number: Option<u64>,
    ) -> Document {
        data.id = number.unwrap_or_else(next_document_id);
        data.document_uri.clone_from(&self.document_uri);
        data.base_uri.clone_from(&self.base_uri);
        let (rest, scope) = (OnceLock::new(), OnceLock::new());
        data.part = Some(Box::new(Part { above, reader: Arc::clone(self), open, rest, scope }));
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
            inner.error.get_or_insert_with(|| error.clone());
            self.failed.store(true, Ordering::Relaxed);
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
        self.place(data, above, false, Some(document.data.id))
    }

    fn read_rest(&self, inner: &mut Inner, top: &Node) -> Result<DocumentData> {
        let again = || Error::unsupported("the content of a node of a streamed document was already read");
        let open = inner.open.last_mut().filter(|o| o.node == *top && o.progress == Progress::Fresh);
        open.ok_or_else(again)?.progress = Progress::Ended;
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

    /// The children of a node are wanted, which is possible once.
    fn start(&self, node: &Node) -> Result<()> {
        self.check()?;
        let mut inner = self.lock();
        match inner.open.iter_mut().rfind(|o| o.node == *node) {
            Some(open) if open.progress == Progress::Fresh => {
                open.progress = Progress::Reading;
                Ok(())
            }
            _ => {
                let error = Error::unsupported("the content of a node of a streamed document was already read");
                inner.error.get_or_insert_with(|| error.clone());
                self.failed.store(true, Ordering::Relaxed);
                Err(error)
            }
        }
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
            inner.skip()?;
            if let Some(open) = inner.open.get_mut(place) {
                open.progress = Progress::Ended;
            }
            return Ok(Step::End);
        }
        let parent = open.node.clone();
        match inner.next_event()? {
            None | Some(NodeEvent::End) => {
                if let Some(open) = inner.open.get_mut(place) {
                    open.progress = Progress::Ended;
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
        let node = self.part(parent, event)?;
        if is_element || self.watched.load(Ordering::Relaxed) {
            let progress = if is_element { Progress::Fresh } else { Progress::Ended };
            inner.open.push(Open { node: node.clone(), progress });
        }
        Ok(node)
    }

    /// Leaves the innermost node. `Some` is what has to be reported first.
    fn leave(self: &Arc<Self>, inner: &mut Inner) -> Result<Option<Step>> {
        let Some(open) = inner.open.last_mut() else { return Ok(None) };
        let watched = self.watched.load(Ordering::Relaxed);
        if open.progress == Progress::Fresh && open.node.holders() > 1 {
            // Somebody will need it.
            let node = open.node.clone();
            let document = node.document();
            let data = self.read_rest(inner, &node)?;
            let part = document.data.part.as_ref();
            let above = part.and_then(|p| p.above.clone());
            let rest = self.place(data, above, false, Some(document.data.id));
            if let Some(part) = part {
                let _ = part.rest.set(rest);
            }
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
    fn next_event(&mut self) -> Result<Option<NodeEvent>> {
        match &mut self.source {
            Some(source) => source.next_event(),
            None => Err(Error::unsupported("the streamed document was closed")),
        }
    }

    /// Reads up to the end of the innermost node.
    fn skip(&mut self) -> Result<()> {
        let mut depth = 1_usize;
        while depth > 0 {
            match self.next_event()? {
                None => return Ok(()),
                Some(NodeEvent::End) => depth -= 1,
                Some(NodeEvent::Start(_)) => depth += 1,
                Some(_) => {}
            }
        }
        Ok(())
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
            for (name, value, ty) in start.attributes {
                builder.typed_attribute(name, &value, ty)?;
            }
            Ok(())
        }
        NodeEvent::End => builder.end_element(),
        NodeEvent::Text(text) => {
            builder.text(&text);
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
        let mut source = Box::new(Ahead { source, next: None });
        source.next = Some(source.source.next_event()?);
        let mut builder = DocumentBuilder::new();
        for (name, entity) in source.unparsed_entities() {
            builder.unparsed_entity(&name, entity);
        }
        let document_uri: Option<Arc<str>> = document_uri.map(Arc::from);
        let reader = Arc::new(Reader {
            inner: Mutex::new(Inner { source: Some(source), open: Vec::new(), error: None }),
            failed: AtomicBool::new(false),
            watched: AtomicBool::new(false),
            kept: AtomicU64::new(0),
            base_uri: base_uri.map(Arc::from).or_else(|| document_uri.clone()),
            document_uri,
        });
        let root = reader.place(builder.finish_data()?, None, true, None).root_of_part();
        reader.lock().open.push(Open { node: root.clone(), progress: Progress::Fresh });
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
        self.reader.lock().source.as_ref().map_or(0, |s| s.spent())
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
        inner.source = None;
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

/// A source whose next event may already be known.
struct Ahead {
    source: Box<dyn NodeSource>,
    next: Option<Option<NodeEvent>>,
}

impl NodeSource for Ahead {
    fn next_event(&mut self) -> Result<Option<NodeEvent>> {
        match self.next.take() {
            Some(known) => Ok(known),
            None => self.source.next_event(),
        }
    }

    fn unparsed_entities(&self) -> Vec<(String, UnparsedEntity)> {
        self.source.unparsed_entities()
    }

    fn spent(&self) -> u64 {
        self.source.spent()
    }
}

/// The children of a node, one after the other. Those of a node that is being
/// read are gone afterwards, unless somebody still has them when the next one
/// is wanted.
pub struct Children(Source);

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
    /// How many handles of nodes in the same tree there are.
    pub fn holders(&self) -> usize {
        Arc::strong_count(&self.document().data)
    }

    /// Whether the content of this node is still to be read.
    pub fn is_unread(&self) -> bool {
        self.open_part().is_some_and(|p| p.rest.get().is_none())
    }

    /// Whether there is another handle of a node in the same tree.
    pub fn is_shared(&self) -> bool {
        self.holders() > 1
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

    /// The children of this node, which are only read when they are wanted.
    pub fn read_children(&self) -> Children {
        match self.open_part() {
            Some(part) if part.rest.get().is_none() => {
                Children(Source::Reader(Arc::clone(&part.reader), self.clone(), false))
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
        loop {
            match part.reader.step(self, true)? {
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
        assert_eq!(document.check().unwrap_err().code().local_name(), "PGNX0002");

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
