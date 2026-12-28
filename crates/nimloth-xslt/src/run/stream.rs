//! Documents that are read while templates are executed (§2.10, ADR 0031):
//! opening them, going through the items of an expression one by one, and
//! accumulators for what was read so far.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::{Interner, ResourceReader, unusable_document};
use nimloth_xdm::node::WeakDocument;
use nimloth_xdm::{
    Error, Item, Node, NodeEvent, NodeKind, NodeSource, Result, Resume, Sequence, StreamedDocument, UnparsedEntity,
};
use nimloth_xml::{DocumentReader, ParseOptions};
use nimloth_xpath::{Focus, Host, Joining, PathReader};

use super::accumulate::{Shared, Values};
use super::group::{Group, collation_of, within_group};
use super::tree::Out;
use super::{Cx, Frame, Runtime, is_fatal};
use crate::ir::{Content, ForEachGroup, GroupBy, SizeUse, Validate, Xp};
use crate::space::Stripping;

/// How many places are remembered before those that nobody needs are removed.
const MIN_PRUNED: usize = 64;

/// Receives items with their position and the size of the focus, and returns
/// whether that is enough.
type Visit<'v> = &'v mut dyn FnMut(Item, usize, usize, &mut Frame) -> Result<bool>;

/// A place, and the part of the document that it is for once that was passed.
type Known = (Option<Vec<WeakDocument>>, Rc<Place>);

/// A document that is being read.
pub(crate) struct Stream {
    document: StreamedDocument,
    /// The steps of reading that the budget knows about.
    charged: Cell<u64>,
    /// The accumulators that it has.
    accumulators: Rc<[usize]>,
    /// Their values for what was read so far; nothing at the start.
    running: RefCell<Vec<Option<Result<Sequence>>>>,
    /// The open nodes, and others that somebody still has, by the number of
    /// their part of the document.
    places: RefCell<HashMap<u64, Known>>,
    /// When to look for places that nobody needs.
    prune_at: Cell<usize>,
}

/// A value before or after a node.
type Moment = OnceCell<Result<Sequence>>;

/// The values of the accumulators at a node.
pub(crate) struct Place {
    accumulators: Rc<[usize]>,
    before: Vec<Moment>,
    after: Vec<Moment>,
    /// The values for the content of the node, if that is in memory.
    tables: RefCell<HashMap<usize, (Shared, bool)>>,
    /// The accumulators whose values are being computed.
    busy: RefCell<Vec<(usize, bool)>>,
    /// Whether the whole node was passed.
    passed: Cell<bool>,
}

/// A document with the errors of `fn:doc`.
struct Reading {
    source: Box<dyn NodeSource>,
    uri: Arc<str>,
}

impl NodeSource for Reading {
    fn next_event(&mut self) -> Result<Option<NodeEvent>> {
        self.source.next_event().map_err(|e| unusable_document(&self.uri, e))
    }

    fn unparsed_entities(&self) -> Vec<(String, UnparsedEntity)> {
        self.source.unparsed_entities()
    }

    fn spent(&self) -> u64 {
        self.source.spent()
    }

    fn checkpoint(&self) -> Option<Box<dyn Resume>> {
        Some(Box::new(ReadingLater { source: self.source.checkpoint()?, uri: Arc::clone(&self.uri) }))
    }

    fn can_resume(&self) -> bool {
        self.source.can_resume()
    }
}

/// The same from a place in the document.
struct ReadingLater {
    source: Box<dyn Resume>,
    uri: Arc<str>,
}

impl Resume for ReadingLater {
    fn resume(&self) -> Result<Box<dyn NodeSource>> {
        let source = self.source.resume().map_err(|e| unusable_document(&self.uri, e))?;
        Ok(Box::new(Reading { source, uri: Arc::clone(&self.uri) }))
    }
}

impl Stream {
    pub fn root(&self) -> &Node {
        self.document.root()
    }

    /// The error that ended the document, if there is one.
    pub fn check(&self) -> Result<()> {
        self.document.check()
    }
}

impl Runtime {
    /// Starts reading the document at a URI. `None` if it has to be in memory.
    pub fn open_stream(
        self: &Rc<Self>,
        uri: &str,
        package: usize,
        accumulators: &[usize],
        validate: Option<&Validate>,
        options: ParseOptions,
    ) -> Result<Option<Rc<Stream>>> {
        if self.program.not_streamable || options.skip_unknown_entities || options.xinclude {
            return Ok(None);
        }
        self.reads_text(uri, false)?;
        let Some(input) = self.xpath.resources.reader(uri) else { return Ok(None) };
        let ResourceReader { input, again } = input.map_err(|e| Error::new("FODC0002", e))?;
        self.reads_text(uri, true)?;
        let max_steps = self.budget().remaining().min(options.max_steps);
        let options = options
            .document_uri(uri.to_owned())
            .line_numbers(true)
            .max_steps(max_steps)
            .cancellation(self.budget().cancellation().cloned());
        let mut reader = DocumentReader::new(input, &options)
            .map_err(|e| if validate.is_some() { unusable_document(uri, e) } else { e })?;
        if let Some(again) = again {
            reader = reader.reopening(again);
        }
        let mut source: Box<dyn NodeSource> = Box::new(reader);
        if let Some(validate) = validate {
            // An instruction reads it, and gets the errors of `fn:doc` (§18.1).
            source = self.validate_source(Box::new(Reading { source, uri: Arc::from(uri) }), uri, validate)?;
        }
        let package_of = self.program.packages.get(package);
        if package_of.is_some_and(|p| !p.spaces.is_empty() || (p.strip_types && validate.is_some())) {
            source = Box::new(Stripping::new(source, Arc::clone(&self.program), package));
        }
        let document = StreamedDocument::open(source, Some(uri), None)?;
        if !accumulators.is_empty() {
            document.watch_all();
        }
        document.remember(self.remembered);
        Ok(Some(Rc::new(Stream {
            document,
            charged: Cell::new(0),
            accumulators: accumulators.into(),
            running: RefCell::new(vec![None; accumulators.len()]),
            places: RefCell::default(),
            prune_at: Cell::new(MIN_PRUNED),
        })))
    }

    /// Runs a part of the program with a streamed document, whose root it gets.
    pub fn with_stream<T>(self: &Rc<Self>, stream: &Rc<Stream>, work: impl FnOnce(Node) -> Result<T>) -> Result<T> {
        self.with_streams(std::slice::from_ref(stream), || work(stream.document.root().clone()))
    }

    /// The same with several documents that are read at the same time.
    pub fn with_streams<T>(self: &Rc<Self>, streams: &[Rc<Stream>], work: impl FnOnce() -> Result<T>) -> Result<T> {
        let before = self.streams.borrow().len();
        self.streams.borrow_mut().extend(streams.iter().cloned());
        self.streamed.set(self.streamed.get() + streams.len());
        let result = self.xpath.documents.with_streams(streams.iter().map(|s| s.document.handle()), || {
            for stream in streams.iter().filter(|s| !s.accumulators.is_empty()) {
                Rc::clone(self).watch(stream.document.root(), false)?;
            }
            work()
        });
        // What was computed from a malformed document does not count.
        let settled = self.settle();
        self.streams.borrow_mut().truncate(before);
        settled?;
        result
    }

    /// A reader for the nodes that an expression selects in a document, if it
    /// is made of steps down.
    pub(super) fn path_reader<'x>(
        self: &Rc<Self>,
        xp: &'x Xp,
        cx: &Cx,
        frame: &Frame,
    ) -> Result<Option<PathReader<'x>>> {
        let Xp::Expression(expression, variables, package) = xp else { return Ok(None) };
        self.within(cx, *package, |host| {
            expression.path_reader(&self.xpath, host, cx.focus.as_ref(), &|i| self.variable(variables, i, frame))
        })
    }

    /// The next of these nodes.
    pub(super) fn read_node(
        self: &Rc<Self>,
        reader: &mut PathReader<'_>,
        xp: &Xp,
        cx: &Cx,
        frame: &Frame,
    ) -> Result<Option<Node>> {
        let Xp::Expression(expression, variables, package) = xp else { return Ok(None) };
        self.within(cx, *package, |host| {
            expression.read_node(reader, &self.xpath, host, &|i| self.variable(variables, i, frame))
        })
    }

    /// Does something that expressions do, with what functions need.
    fn within<T>(self: &Rc<Self>, cx: &Cx, package: usize, work: impl FnOnce(&Rc<dyn Host>) -> Result<T>) -> Result<T> {
        let host: Rc<dyn Host> = Rc::clone(self) as Rc<dyn Host>;
        let current = self.current.replace(Rc::clone(&cx.dynamic));
        let outer = self.package.replace(package);
        let result = work(&host);
        self.current.replace(current);
        self.package.set(outer);
        self.settle()?;
        result
    }

    /// Reports errors that occurred while something was read that had to be in
    /// memory, and takes the steps of reading from the budget.
    #[inline(never)]
    pub fn settle(&self) -> Result<()> {
        for stream in self.streams.borrow().iter() {
            let spent = stream.document.spent();
            let before = stream.charged.replace(spent);
            self.budget().spend(spent.saturating_sub(before))?;
            stream.document.check()?;
        }
        Ok(())
    }

    /// Whether items can come from a document that is being read.
    pub fn may_read(&self) -> bool {
        self.xpath.documents.may_read()
    }

    /// Whether something may ask for the size of a focus.
    pub(super) fn needs_size(&self, size: SizeUse) -> bool {
        size.here || size.in_calls && self.program.uses_size
    }

    /// Visits the items of an expression. Streamed nodes come one by one, as
    /// they are read; the size of the focus is not known then. Returns whether
    /// `visit` ended it. With `sized`, the size matters, and items that are not
    /// nodes of the document wait until it is known.
    #[inline(never)]
    pub fn each(self: &Rc<Self>, xp: &Xp, sized: bool, cx: &Cx, frame: &mut Frame, visit: Visit<'_>) -> Result<bool> {
        let expression = match xp {
            Xp::Expression(expression, variables, package) if self.may_read() && expression.constant().is_none() => {
                (expression, variables, *package)
            }
            _ => {
                let value = self.eval(xp, cx, frame)?;
                return each_of(&value, 0, frame, visit);
            }
        };
        let (expression, variables, package) = expression;
        let host: Rc<dyn Host> = Rc::clone(self) as Rc<dyn Host>;
        // The instructions for an item change the variables.
        let own = frame.to_vec();
        let mut join = frame.join.take();
        let previous = self.current.replace(Rc::clone(&cx.dynamic));
        let outer = self.package.replace(package);
        let mut position = 0;
        let mut waiting: Vec<Item> = Vec::new();
        let result = expression.visit_hosted(
            &self.xpath,
            &host,
            cx.focus.as_ref(),
            cx.item(),
            (&|index| self.variable(variables, index, &own), join.lend()),
            &mut |item, passing, mut join| {
                let is_streamed = item.as_node().is_some_and(Node::is_streamed);
                if !(is_streamed && passing) && sized {
                    self.xpath.limits.check_sequence_length(waiting.len() + 1)?;
                    waiting.push(item);
                    return Ok(false);
                }
                position += 1;
                self.settle()?;
                // The expression goes on later.
                let current = self.current.replace(Rc::clone(&previous));
                let package = self.package.replace(outer);
                let result = visit(item, position, position, &mut frame.joined(join.lend()));
                self.current.replace(current);
                self.package.set(package);
                result
            },
        );
        self.current.replace(previous);
        self.package.set(outer);
        frame.join.set(join);
        self.settle()?;
        if result? {
            return Ok(true);
        }
        each_of(&Sequence::from_vec(waiting), position, frame, visit)
    }

    /// Visits the children of a node in the same way.
    #[inline(never)]
    pub fn each_child(
        self: &Rc<Self>,
        node: &Node,
        mut join: Joining<'_>,
        visit: &mut dyn FnMut(Item, usize, usize, Joining<'_>) -> Result<()>,
    ) -> Result<()> {
        if !self.may_read() || !node.is_unread() {
            let children: Vec<Node> = node.children().collect();
            self.settle()?;
            self.budget().spend_items(children.len())?;
            let size = children.len();
            for (index, child) in children.into_iter().enumerate() {
                visit(Item::Node(child), index + 1, size, Joining::alone())?;
            }
            return Ok(());
        }
        let branch = self.branch.borrow().clone();
        let shared = join.lend().children(node, &mut |child, position, join| {
            self.settle()?;
            // Another branch may be the one that reads.
            let reading = self.branch.replace(branch.clone());
            let result = visit(Item::Node(child), position, position, join);
            self.branch.replace(reading);
            result
        });
        if let Some(read) = shared {
            return read.and_then(|()| self.settle());
        }
        let mut children = node.read_children();
        let mut position = 0;
        while let Some(child) = children.next(&mut |node, left| Rc::clone(self).watch(node, left))? {
            self.settle()?;
            position += 1;
            visit(Item::Node(child), position, position, Joining::alone())?;
        }
        self.settle()
    }

    /// `xsl:for-each-group` for adjacent items, with one group after the other.
    #[inline(never)]
    pub(super) fn streamed_groups(
        self: &Rc<Self>,
        i: &ForEachGroup,
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let outer = cx.without_rule();
        let keys = outer.temporary();
        let mut interner = Interner::new(collation_of(self, i, cx, frame)?, self.xpath.implicit_timezone);
        let mut last: Option<Vec<u32>> = None;
        let mut open: Option<Group> = None;
        let mut count = 0;
        let mut run = |group: Option<Group>, frame: &mut Frame| -> Result<()> {
            let Some(group) = group else { return Ok(()) };
            count += 1;
            self.exec(&i.body, &within_group(&group, count, count, &outer), frame, out).map(|_| ())
        };
        self.each(&i.select, false, cx, frame, &mut |item, position, size, frame| {
            let mut key = None;
            let (starts, ends) = match &i.by {
                GroupBy::StartingWith(pattern) => (self.matches(pattern, &item, frame)?, false),
                GroupBy::EndingWith(pattern) => (false, self.matches(pattern, &item, frame)?),
                GroupBy::Key(xp) | GroupBy::Adjacent(xp) => {
                    let cx = keys.focused(item.clone(), position, size);
                    let atoms = self.atomize(&self.eval(xp, &cx, frame)?)?;
                    super::group::check_adjacent(i, &atoms)?;
                    let numbers: Vec<u32> = atoms.iter().map(|a| interner.intern(a)).collect();
                    key = Some(atoms.into_iter().map(super::group::as_key).collect::<Sequence>());
                    let starts = last.as_ref() != Some(&numbers);
                    last = Some(numbers);
                    (starts, false)
                }
            };
            if starts {
                run(open.take(), frame)?;
            }
            open.get_or_insert_with(|| Group { items: Vec::new(), key }).items.push(item);
            if ends {
                run(open.take(), frame)?;
            }
            Ok(false)
        })?;
        run(open, frame)
    }

    /// The stream that a node belongs to.
    fn stream_of(&self, node: &Node) -> Option<Rc<Stream>> {
        let root = node.root();
        self.streams.borrow().iter().rev().find(|s| *s.document.root() == root).cloned()
    }

    /// Whether the document of a streamed node is still being read.
    pub(super) fn is_open(&self, node: &Node) -> bool {
        self.stream_of(node).is_some_and(|s| s.accumulators.is_empty())
    }

    /// The place of the part of a document that a node is in.
    pub(super) fn place_of(&self, node: &Node) -> Option<Rc<Place>> {
        let stream = self.stream_of(node)?;
        let places = stream.places.borrow();
        places.get(&node.document().id()).map(|(_, place)| Rc::clone(place))
    }

    /// A node starts, or it was passed.
    pub(super) fn watched(self: &Rc<Self>, node: &Node, left: bool) -> Result<()> {
        let Some(stream) = self.stream_of(node) else { return Ok(()) };
        let number = node.document().id();
        if let Some(node) = stream.document.take_rewound() {
            self.restore(&stream, &node);
        }
        if !left {
            // Somebody has the node from when it was read before.
            let known = stream.places.borrow().get(&number).filter(|(node, _)| is_alive(node)).cloned();
            if let Some((_, place)) = known {
                return (0..place.before.len())
                    .try_for_each(|index| self.moment(&stream, &place, index, node, false).map(|_| ()));
            }
            let moments = || stream.accumulators.iter().map(|_| Moment::new()).collect();
            let accumulators = Rc::clone(&stream.accumulators);
            let place = Rc::new(Place {
                accumulators,
                before: moments(),
                after: moments(),
                tables: RefCell::default(),
                busy: RefCell::default(),
                passed: Cell::new(false),
            });
            stream.places.borrow_mut().insert(number, (None, Rc::clone(&place)));
            for index in 0..place.before.len() {
                self.moment(&stream, &place, index, node, false)?;
            }
            return Ok(());
        }
        let place = stream.places.borrow().get(&number).map(|(_, place)| Rc::clone(place));
        let Some(place) = place else { return Ok(()) };
        place.passed.set(true);
        for index in 0..place.after.len() {
            self.moment(&stream, &place, index, node, true)?;
        }
        let mut places = stream.places.borrow_mut();
        if places.get(&number).is_some_and(|(node, _)| is_alive(node)) {
            return Ok(());
        }
        let others = node.others();
        if others.is_empty() {
            places.remove(&number);
            return Ok(());
        }
        places.insert(number, (Some(others), place));
        if places.len() >= stream.prune_at.get() {
            places.retain(|_, (weak, _)| weak.is_none() || is_alive(weak));
            stream.prune_at.set((2 * places.len()).max(MIN_PRUNED));
        }
        Ok(())
    }

    /// Goes back to the values before the content of a node.
    fn restore(&self, stream: &Stream, node: &Node) {
        let place = stream.places.borrow().get(&node.document().id()).map(|(_, place)| Rc::clone(place));
        let Some(place) = place else { return };
        for (value, before) in stream.running.borrow_mut().iter_mut().zip(&place.before) {
            *value = before.get().cloned();
        }
    }

    /// The value of an accumulator before or after the node of a place. For the
    /// second, the content is in memory, or it was passed.
    fn moment(
        self: &Rc<Self>,
        stream: &Stream,
        place: &Place,
        index: usize,
        node: &Node,
        after: bool,
    ) -> Result<Sequence> {
        let moments = if after { &place.after } else { &place.before };
        let (Some(moment), Some(accumulator)) = (moments.get(index), place.accumulators.get(index)) else {
            return Err(does_not_apply());
        };
        if let Some(value) = moment.get() {
            // The content was read again since.
            if let Some(running) = stream.running.borrow_mut().get_mut(index) {
                *running = Some(value.clone());
            }
            // Errors only count if somebody wants the value.
            return Ok(value.clone().unwrap_or_default());
        }
        let running = stream.running.borrow().get(index).cloned().flatten();
        let program = Arc::clone(&self.program);
        let Some(declared) = program.accumulators.get(*accumulator) else { return Err(does_not_apply()) };
        if place.busy.borrow().contains(&(index, after)) {
            return Err(circular());
        }
        place.busy.borrow_mut().push((index, after));
        let value = self.xpath.documents.without_reading(|| {
            let has_content = matches!(node.kind(), NodeKind::Document | NodeKind::Element) && !node.is_unread();
            if after && has_content {
                return self.value_in(place, index, node, node.identity().1, true);
            }
            let value = match running {
                Some(value) => value?,
                None => self.initial_value(declared, node)?,
            };
            self.accumulate_at(declared, node, after, value)
        });
        place.busy.borrow_mut().pop();
        if let Err(error) = &value {
            if is_fatal(error) {
                return value;
            }
        }
        if let Some(running) = stream.running.borrow_mut().get_mut(index) {
            *running = Some(value.clone());
        }
        // Errors only count if somebody wants the value.
        let _ = moment.set(value.clone());
        Ok(value.unwrap_or_default())
    }

    /// The value at a node in the content of `top`, the node of a place.
    fn value_in(
        self: &Rc<Self>,
        place: &Place,
        index: usize,
        top: &Node,
        number: u32,
        after: bool,
    ) -> Result<Sequence> {
        let known = place.tables.borrow().get(&index).cloned();
        let (values, complete) = match known {
            Some(known) => known,
            None => {
                let start =
                    place.before.get(index).and_then(Moment::get).cloned().unwrap_or_else(|| Err(circular()))?;
                let Some(accumulator) = place.accumulators.get(index) else { return Err(does_not_apply()) };
                let values: Shared = Rc::new(RefCell::new(Values::default()));
                place.tables.borrow_mut().insert(index, (Rc::clone(&values), false));
                let program = Arc::clone(&self.program);
                if let Some(declared) = program.accumulators.get(*accumulator) {
                    if let Err(e) = self.accumulate(declared, top, Some(start), &values) {
                        place.tables.borrow_mut().remove(&index);
                        return Err(e);
                    }
                }
                place.tables.borrow_mut().insert(index, (Rc::clone(&values), true));
                (values, true)
            }
        };
        let values = values.borrow();
        match values.get(number, after) {
            Some(value) => Ok(value),
            None if complete => Ok(Sequence::empty()),
            None => Err(circular()),
        }
    }

    /// The value of an accumulator at a node of a place. `number` is that of the
    /// node in the part of the document whose top is `top`.
    pub(super) fn accumulated_at(
        self: &Rc<Self>,
        accumulator: usize,
        place: &Place,
        top: &Node,
        number: u32,
        after: bool,
    ) -> Result<Sequence> {
        let index = place.accumulators.iter().position(|a| *a == accumulator).ok_or_else(does_not_apply)?;
        if number != top.identity().1 {
            return self.value_in(place, index, top, number, after);
        }
        let moments = if after { &place.after } else { &place.before };
        let is_tree = matches!(top.kind(), NodeKind::Document | NodeKind::Element);
        if let Some(value) = moments.get(index).and_then(Moment::get) {
            // With all of the content, errors are the same as without streaming.
            return match value {
                Ok(_) if !after && is_tree && !top.is_unread() => self.value_in(place, index, top, number, false),
                value => value.clone(),
            };
        }
        if after && is_tree && !place.passed.get() && !self.may_read() {
            top.keep();
        }
        if after && is_tree && !top.is_unread() {
            return self.value_in(place, index, top, number, true);
        }
        let Some(stream) = self.stream_of(top) else {
            return Err(Error::unsupported("the value of the accumulator is not known any more"));
        };
        if after {
            if place.before.get(index).is_some_and(|m| m.get().is_none()) {
                return Err(circular());
            }
            if is_tree && !place.passed.get() {
                top.read_to_end(&mut |node, left| Rc::clone(self).watch(node, left))?;
                self.settle()?;
                // The rule can ask for the values of others here.
                place.passed.set(true);
            }
        }
        self.moment(&stream, place, index, top, after)?;
        moments.get(index).and_then(Moment::get).cloned().unwrap_or_else(|| Err(circular()))
    }

    /// The text for a node with simple content, from the items of an expression
    /// that may be read one by one.
    pub(super) fn simple_select(
        self: &Rc<Self>,
        content: &Content,
        separator: &str,
        cx: &Cx,
        frame: &mut Frame,
    ) -> Result<String> {
        match content {
            Content::Select(xp) if self.may_read() => {
                let mut text = super::exec::Simple::default();
                self.each(xp, false, cx, frame, &mut |item, _, _, _| {
                    self.add_simple(&mut text, &item, separator).map(|()| false)
                })?;
                self.settle()?;
                Ok(text.finish())
            }
            _ => {
                let value = self.content(content, cx, frame)?;
                self.simple(&value, separator)
            }
        }
    }

    /// The first value of an accumulator.
    pub(super) fn initial_value(self: &Rc<Self>, declared: &crate::ir::Accumulator, root: &Node) -> Result<Sequence> {
        let cx = Cx { focus: Some(Focus::on(Item::Node(root.clone()))), dynamic: Rc::clone(&self.blank) };
        let value = self.eval(&declared.initial, &cx, &Frame::of(&mut []))?;
        match &declared.ty {
            Some(ty) => self.convert(value, ty, "XPTY0004"),
            None => Ok(value),
        }
    }
}

/// Visits items that are there, after `before` others.
fn each_of(value: &Sequence, before: usize, frame: &mut Frame, visit: Visit<'_>) -> Result<bool> {
    let size = before + value.len();
    for (index, item) in value.iter().enumerate() {
        if visit(item.clone(), before + index + 1, size, frame)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether somebody has a node that was passed.
fn is_alive(node: &Option<Vec<WeakDocument>>) -> bool {
    node.as_ref().is_some_and(|parts| parts.iter().any(WeakDocument::is_alive))
}

fn circular() -> Error {
    Error::new("XTDE3400", "the value of the accumulator depends on itself")
}

pub(super) fn does_not_apply() -> Error {
    Error::new(
        "XTDE3362",
        "the accumulator does not apply to the document: 'use-accumulators' of xsl:source-document, \
         xsl:merge-source or the initial mode has to name it",
    )
}
