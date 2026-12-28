//! Expressions over documents that are read piece by piece (ADR 0031).
//!
//! Steps down from a node whose content is still to be read go through its
//! descendants as they are read, and nothing stays of those that the
//! expression does not select. That is possible once for each node, which the
//! analysis of streamability guarantees for the program as a whole; where the
//! evaluation looks at a node more often than that, such as in predicates, it
//! does not [read](Documents::without_reading), and the content is kept.

use std::any::Any;
use std::cell::{Cell, Ref, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::FunctionDefinition;
use nimloth_xdm::node::{Axis, Children, StreamHandle};
use nimloth_xdm::types::ItemType;
use nimloth_xdm::{AtomicValue, Error, Item, Node, NodeKind, Result, Sequence};

use super::joint::{Interest, Joining, Listener};
use super::path::{document_order, matches, selected_position};
use super::{Documents, Evaluator, Focus};
use crate::ast::NodeTest;
use crate::compile::infer::{position_independent, reads_size};
use crate::compile::ir::{Ir, IrKind, SetOp};

/// How many alternative paths are followed at the same time.
const MAX_PATHS: usize = 64;

/// How many values are aggregated at once.
const CHUNK: usize = 4096;

/// See [`Documents::set_waiting_size`].
const WAITING: usize = 1 << 17;

/// Whether expressions read streamed documents.
#[derive(Debug, Default)]
pub(super) struct Reading {
    /// The documents that are open.
    open: RefCell<Vec<StreamHandle>>,
    off: Cell<bool>,
    waiting: Cell<Option<usize>>,
}

impl Documents {
    /// Runs a program with streamed documents.
    pub fn with_streams<T>(&self, streams: impl Iterator<Item = StreamHandle>, work: impl FnOnce() -> T) -> T {
        let before = self.reading.open.borrow().len();
        self.reading.open.borrow_mut().extend(streams);
        let off = self.reading.off.replace(false);
        let result = work();
        self.reading.open.borrow_mut().truncate(before);
        self.reading.off.set(off);
        result
    }

    /// Whether there is a streamed document.
    pub fn is_streaming(&self) -> bool {
        !self.reading.open.borrow().is_empty()
    }

    /// Whether expressions may go through the content of streamed documents
    /// without keeping it.
    pub fn may_read(&self) -> bool {
        !self.reading.off.get() && self.is_streaming()
    }

    pub(super) fn open_streams(&self) -> Ref<'_, Vec<StreamHandle>> {
        self.reading.open.borrow()
    }

    /// How much of the results of branches can wait in memory until those of others
    /// are complete, as a number of nodes.
    pub fn set_waiting_size(&self, nodes: usize) {
        self.reading.waiting.set(Some(nodes));
    }

    pub(super) fn waiting_size(&self) -> usize {
        self.reading.waiting.get().unwrap_or(WAITING)
    }

    /// Evaluates something that is not the only one to use the nodes that it
    /// sees: their content is kept in memory if it is needed.
    pub fn without_reading<T>(&self, work: impl FnOnce() -> T) -> T {
        let before = self.reading.off.replace(true);
        let result = work();
        self.reading.off.set(before);
        result
    }
}

struct Step<'i> {
    axis: Axis,
    test: &'i NodeTest,
    predicates: Vec<&'i Ir>,
    /// Whether the predicates depend on positions.
    positional: bool,
}

impl Step<'_> {
    /// Whether no other node can pass, after those that were counted: there is
    /// only one at the position that a predicate asks for.
    fn is_over(&self, counts: Option<&Counts>) -> bool {
        let Some(counts) = counts else { return false };
        let counts = counts.borrow();
        self.predicates.iter().zip(counts.iter()).any(|(predicate, count)| {
            let position = predicate.as_const().and_then(selected_position);
            position.is_some_and(|position| position.is_none_or(|p| p <= *count))
        })
    }
}

/// How many nodes each predicate has seen, if positions matter.
type Counts = Rc<RefCell<Vec<usize>>>;

/// Steps from one place: that of an expression, or the context item.
#[derive(Clone)]
struct Path<'i> {
    head: Option<&'i Ir>,
    steps: Vec<Rc<Step<'i>>>,
}

/// What is selected of the nodes that paths reach.
enum Select {
    /// Those of any of the paths with the bits.
    Any(u64),
    Set(SetOp, Box<Select>, Box<Select>),
}

impl Select {
    fn selects(&self, reached: u64) -> bool {
        match self {
            Select::Any(bits) => reached & bits != 0,
            Select::Set(SetOp::Union, a, b) => a.selects(reached) || b.selects(reached),
            Select::Set(SetOp::Intersect, a, b) => a.selects(reached) && b.selects(reached),
            Select::Set(SetOp::Except, a, b) => a.selects(reached) && !b.selects(reached),
        }
    }
}

struct Plan<'i> {
    paths: Vec<Path<'i>>,
    select: Select,
    /// Whether nodes inside of those that are selected do not count.
    outermost: bool,
    /// Whether nodes are used later than when they are passed on.
    keeps: bool,
}

impl<'i> Plan<'i> {
    /// `None` for expressions that are not made of steps down.
    fn of(ir: &'i Ir) -> Option<Self> {
        let (ir, outermost) = match &ir.unkept().kind {
            IrKind::Call { function, args } if is_standard(function, &["outermost"]) => (args.first()?, true),
            _ => (ir, false),
        };
        let mut plan = Plan { paths: Vec::new(), select: Select::Any(0), outermost, keeps: false };
        plan.select = plan.add(ir)?;
        Some(plan)
    }

    fn add(&mut self, ir: &'i Ir) -> Option<Select> {
        if let IrKind::Set(op, a, b) = &ir.kind {
            return Some(Select::Set(*op, Box::new(self.add(a)?), Box::new(self.add(b)?)));
        }
        let first = self.paths.len();
        self.paths.extend(alternatives(ir, 0)?);
        let bits = (first..self.paths.len()).try_fold(0, |bits, i| Some(bits | 1_u64.checked_shl(i as u32)?))?;
        (self.paths.len() <= MAX_PATHS).then_some(Select::Any(bits))
    }
}

/// The paths that an expression stands for.
fn alternatives(ir: &Ir, depth: usize) -> Option<Vec<Path<'_>>> {
    if depth > MAX_PATHS {
        return None;
    }
    let ir = ir.unkept();
    match &ir.kind {
        IrKind::ContextItem => Some(vec![Path { head: None, steps: Vec::new() }]),
        IrKind::Root | IrKind::LocalVar { .. } | IrKind::ExternalVar { .. } => {
            Some(vec![Path { head: Some(ir), steps: Vec::new() }])
        }
        IrKind::Step { axis, test, predicates, .. } => {
            let goes_down = matches!(
                axis,
                Axis::Child
                    | Axis::Descendant
                    | Axis::DescendantOrSelf
                    | Axis::SelfAxis
                    | Axis::Attribute
                    | Axis::Namespace
            );
            let positional = !predicates.iter().all(position_independent);
            if !goes_down || positional && predicates.iter().any(reads_size) {
                return None;
            }
            let step = Step { axis: *axis, test, predicates: predicates.iter().collect(), positional };
            Some(vec![Path { head: None, steps: vec![Rc::new(step)] }])
        }
        IrKind::Set(SetOp::Union, a, b) => {
            let mut paths = alternatives(a, depth + 1)?;
            paths.extend(alternatives(b, depth + 1)?);
            (paths.len() <= MAX_PATHS).then_some(paths)
        }
        IrKind::Filter { base, predicate, .. } if position_independent(predicate) => {
            let mut paths = alternatives(base, depth + 1)?;
            for path in &mut paths {
                let last = path.steps.pop()?;
                let mut predicates = last.predicates.clone();
                predicates.push(predicate);
                path.steps.push(Rc::new(Step { predicates, ..*last }));
            }
            Some(paths)
        }
        IrKind::Path { lhs, rhs } => {
            let (before, after) = (alternatives(lhs, depth + 1)?, alternatives(rhs, depth + 1)?);
            let ends =
                |p: &Path<'_>| p.steps.last().is_some_and(|s| matches!(s.axis, Axis::Attribute | Axis::Namespace));
            let connected = after.iter().all(|p| p.head.is_none()) && !before.iter().any(ends);
            if !connected || before.len() * after.len() > MAX_PATHS {
                return None;
            }
            let mut paths = Vec::with_capacity(before.len() * after.len());
            for first in &before {
                for second in &after {
                    let steps = first.steps.iter().chain(&second.steps).cloned().collect();
                    paths.push(Path { head: first.head, steps });
                }
            }
            Some(paths)
        }
        _ => None,
    }
}

/// A step that is to be tried on the children of a node.
#[derive(Clone)]
struct Active {
    path: usize,
    step: usize,
    counts: Option<Counts>,
}

/// What a node is for the paths.
#[derive(Default)]
struct Arrival {
    /// The paths that end here.
    reached: u64,
    /// The steps for its children, and for further descendants if so.
    active: Vec<Active>,
    /// The steps for attributes and namespaces.
    attributes: Vec<(usize, usize)>,
}

/// An open element, or the document, with the steps for its children.
type Level = (Children, Vec<Active>);

/// The nodes that an expression selects in a document that is being read. They
/// are read when they are asked for, so that several documents can be read at
/// the same time.
pub struct PathReader<'i> {
    plan: Plan<'i>,
    open: Vec<Level>,
    ready: VecDeque<Node>,
}

impl std::fmt::Debug for PathReader<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PathReader").field("open", &self.open.len()).field("ready", &self.ready).finish_non_exhaustive()
    }
}

impl<'i> PathReader<'i> {
    pub(crate) fn new(evaluator: &mut Evaluator<'_>, ir: &'i Ir, focus: Option<&Focus>) -> Result<Option<Self>> {
        let Some((mut plan, origin)) = evaluator.plan(ir, focus)? else { return Ok(None) };
        plan.keeps = true;
        let mut reader = PathReader { plan, open: Vec::new(), ready: VecDeque::new() };
        let ready = &mut reader.ready;
        evaluator.read_first(&reader.plan, &origin, &mut reader.open, &mut |_, node| {
            ready.push_back(node.clone());
            Ok(false)
        })?;
        Ok(Some(reader))
    }

    pub(crate) fn next(&mut self, evaluator: &mut Evaluator<'_>) -> Result<Option<Node>> {
        let ready = &mut self.ready;
        while ready.is_empty() && !self.open.is_empty() {
            evaluator.read_next(&self.plan, &mut self.open, &mut |_, node| {
                ready.push_back(node.clone());
                Ok(false)
            })?;
        }
        Ok(ready.pop_front())
    }
}

/// Receives nodes, and returns whether that is enough.
type Stop<'s, 'a> = &'s mut dyn FnMut(&mut Evaluator<'a>, &Node) -> Result<bool>;
/// The same for items.
type StopItem<'s, 'a> = &'s mut dyn FnMut(&mut Evaluator<'a>, Item) -> Result<bool>;

/// The same with what is shared with others who want the content of the node.
type StopJoined<'s, 'a> = &'s mut dyn FnMut(&mut Evaluator<'a>, &Node, Joining<'_>) -> Result<bool>;

/// The nodes that an expression selects, for content that is read for others
/// as well.
struct PathListener<'l, 'a, 'i> {
    evaluator: &'l mut Evaluator<'a>,
    plan: &'l Plan<'i>,
    stop: StopJoined<'l, 'a>,
    /// The steps for the children of the open nodes.
    levels: Vec<Vec<Active>>,
    /// What the last node was.
    arrival: Arrival,
    /// Whether the node was seen where the paths start.
    started: bool,
    /// Whether `stop` ended it.
    ended: bool,
    /// The state of the program, which others change in the meantime.
    situation: Option<Box<dyn Any>>,
    /// Whether there are predicates.
    evaluates: bool,
    /// What is already known about the first node.
    ready: Option<Interest>,
}

impl PathListener<'_, '_, '_> {
    /// Goes to the state of the program that the expression belongs to, or back.
    fn change_situation(&mut self) {
        if let Some((host, own)) = self.evaluator.env.host.zip(self.situation.as_mut()) {
            host.change_situation(&mut **own);
        }
    }

    fn look_at(&mut self, node: &Node) -> Result<Arrival> {
        if !std::mem::replace(&mut self.started, true) {
            let mut arrival = Arrival::default();
            for path in 0..self.plan.paths.len() {
                self.evaluator.arrive(self.plan, node, path, 0, &mut arrival)?;
            }
            return Ok(arrival);
        }
        let Some(active) = self.levels.last_mut() else { return Ok(Arrival::default()) };
        self.evaluator.spend(1 + active.len())?;
        self.evaluator.arrival(self.plan, node, active)
    }
}

impl Listener for PathListener<'_, '_, '_> {
    fn arrive(&mut self, node: &Node) -> Result<Interest> {
        if let Some(interest) = self.ready.take() {
            return Ok(interest);
        }
        if self.evaluates {
            self.change_situation();
        }
        let arrival = self.look_at(node);
        if self.evaluates {
            self.change_situation();
        }
        self.arrival = arrival?;
        let takes = self.plan.select.selects(self.arrival.reached);
        let has_content = matches!(node.kind(), NodeKind::Element | NodeKind::Document);
        let inside = has_content && !self.arrival.active.is_empty() && !(takes && self.plan.outermost);
        Ok(Interest { takes, inside, attributes: !self.arrival.attributes.is_empty() })
    }

    fn take(&mut self, node: &Node, mut join: Joining<'_>) -> Result<bool> {
        let arrival = std::mem::take(&mut self.arrival);
        self.change_situation();
        let stop = &mut self.stop;
        let done = self.evaluator.emit(self.plan, node, &arrival, &mut |ev, taken| stop(ev, taken, join.lend()));
        self.change_situation();
        self.arrival = arrival;
        self.ended |= done?;
        Ok(self.ended)
    }

    fn enter(&mut self) {
        self.levels.push(std::mem::take(&mut self.arrival.active));
    }

    fn leave(&mut self) {
        self.levels.pop();
    }

    fn is_idle(&self) -> bool {
        self.levels.last().is_none_or(Vec::is_empty)
    }
}

impl<'a> Evaluator<'a> {
    /// Whether expressions read streamed documents now.
    pub(super) fn may_read(&self) -> bool {
        self.env.documents.may_read()
    }

    /// Evaluates something whose nodes are used again later.
    pub(super) fn without_reading<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        let documents = self.env.documents;
        documents.without_reading(|| work(self))
    }

    /// Whether an expression starts at a node whose content is still to be read.
    pub(super) fn reads(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<bool> {
        if !self.may_read() {
            return Ok(false);
        }
        let mut open = vec![ir];
        while let Some(ir) = open.pop().map(Ir::unkept) {
            match &ir.kind {
                IrKind::Path { lhs: first, .. }
                | IrKind::SimpleMap { lhs: first, .. }
                | IrKind::Filter { base: first, .. }
                | IrKind::For { input: first, .. } => open.push(first),
                IrKind::Set(_, a, b) => open.extend([&**a, &**b]),
                IrKind::Call { function, args } if goes_through(function) => open.extend(args.first()),
                IrKind::Step { .. } if is_unread(focus) => return Ok(true),
                _ if self.start(ir, focus)?.is_some_and(|n| n.is_unread()) => return Ok(true),
                _ => {}
            }
        }
        Ok(false)
    }

    /// The node where a path starts that has this expression in front.
    fn start(&mut self, head: &Ir, focus: Option<&Focus>) -> Result<Option<Node>> {
        Ok(match &head.kind {
            IrKind::ContextItem => focus.and_then(|f| f.item.as_node()).cloned(),
            IrKind::Root => focus.and_then(|f| f.item.as_node()).map(Node::root),
            IrKind::LocalVar { .. } | IrKind::ExternalVar { .. } => {
                let value = self.eval(head, focus)?;
                // The items of a longer one may not be in one place yet.
                let only = if value.len() == 1 { value.first() } else { None };
                only.and_then(Item::as_node).cloned()
            }
            _ => None,
        })
    }

    /// Visits the nodes that an expression selects in the content of a node
    /// that is still to be read, in document order. Returns whether `stop` ended
    /// it, or `None` if the expression is not of this kind.
    #[inline(never)]
    pub(super) fn read_path(&mut self, ir: &Ir, focus: Option<&Focus>, stop: Stop<'_, 'a>) -> Result<Option<bool>> {
        match self.plan(ir, focus)? {
            Some((plan, origin)) => self.read_from(&plan, &origin, stop).map(Some),
            None => Ok(None),
        }
    }

    /// The steps of an expression of this kind, and the node that they start at.
    fn plan<'i>(&mut self, ir: &'i Ir, focus: Option<&Focus>) -> Result<Option<(Plan<'i>, Node)>> {
        if !self.reads(ir, focus)? {
            return Ok(None);
        }
        let Some(plan) = Plan::of(ir) else { return Ok(None) };
        if plan.paths.iter().all(|p| p.steps.is_empty()) {
            return Ok(None);
        }
        // All paths must start at the same node.
        let mut origin: Option<Node> = None;
        for path in &plan.paths {
            let node = match path.head {
                Some(head) => self.start(head, focus)?,
                None => focus.and_then(|f| f.item.as_node()).cloned(),
            };
            let Some(node) = node else { return Ok(None) };
            if origin.get_or_insert_with(|| node.clone()) != &node {
                return Ok(None);
            }
        }
        Ok(origin.filter(Node::is_unread).map(|origin| (plan, origin)))
    }

    /// Calls what the language wants to know about every node.
    pub(super) fn watch(&self) -> impl Fn(&Node, bool) -> Result<()> + use<'a> {
        let host = self.env.host;
        move |node, left| host.map_or(Ok(()), |h| Rc::clone(h).watch(node, left))
    }

    fn read_from(&mut self, plan: &Plan<'_>, origin: &Node, stop: Stop<'_, 'a>) -> Result<bool> {
        if self.join.joins(origin) {
            return self.read_joined(plan, origin, &mut |ev, node, _| stop(ev, node));
        }
        self.read_alone(plan, origin, stop)
    }

    /// Reads for others as well, if they wait for the same content.
    #[inline(never)]
    fn read_joined(&mut self, plan: &Plan<'_>, origin: &Node, stop: StopJoined<'_, 'a>) -> Result<bool> {
        let mut join = std::mem::take(&mut self.join);
        let situation = self.env.host.map(|host| host.situation());
        let evaluates = plan.paths.iter().flat_map(|p| &p.steps).any(|s| !s.predicates.is_empty());
        let mut listener = PathListener {
            evaluates,
            evaluator: self,
            plan,
            stop,
            levels: Vec::new(),
            arrival: Arrival::default(),
            started: false,
            ended: false,
            situation,
            ready: None,
        };
        let interest = listener.arrive(origin)?;
        if !interest.inside {
            // The content is still there for what comes next.
            if interest.takes || interest.attributes {
                listener.take(origin, join.lend())?;
            }
            let ended = listener.ended;
            self.join = join;
            return Ok(ended);
        }
        listener.ready = Some(interest);
        if let Some(join) = join.at(origin) {
            join.read(&mut listener, origin)?;
        }
        Ok(listener.ended)
    }

    fn read_alone(&mut self, plan: &Plan<'_>, origin: &Node, stop: Stop<'_, 'a>) -> Result<bool> {
        let mut open = Vec::new();
        if self.read_first(plan, origin, &mut open, stop)? {
            return Ok(true);
        }
        while !open.is_empty() {
            if self.read_next(plan, &mut open, stop)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Visits the node where the paths start, and gets ready for the others.
    fn read_first(
        &mut self,
        plan: &Plan<'_>,
        origin: &Node,
        open: &mut Vec<Level>,
        stop: Stop<'_, 'a>,
    ) -> Result<bool> {
        let mut arrival = Arrival::default();
        for path in 0..plan.paths.len() {
            self.arrive(plan, origin, path, 0, &mut arrival)?;
        }
        let holders = origin.holders();
        if self.emit(plan, origin, &arrival, stop)? {
            return Ok(true);
        }
        if !arrival.active.is_empty() && !(plan.outermost && plan.select.selects(arrival.reached)) {
            // If somebody has the node now, it needs all of its content.
            if origin.holders() > holders {
                origin.keep();
            }
            open.push((origin.read_children(), arrival.active));
        }
        Ok(false)
    }

    /// Visits the next node.
    fn read_next(&mut self, plan: &Plan<'_>, open: &mut Vec<Level>, stop: Stop<'_, 'a>) -> Result<bool> {
        let Some((children, active)) = open.last_mut() else { return Ok(false) };
        self.spend(1 + active.len())?;
        let Some(node) = children.next(&mut self.watch())? else {
            open.pop();
            return Ok(false);
        };
        let arrival = self.arrival(plan, &node, active)?;
        if active.is_empty() {
            open.pop();
        }
        if self.emit(plan, &node, &arrival, stop)? {
            return Ok(true);
        }
        if plan.outermost && plan.select.selects(arrival.reached) {
            return Ok(false);
        }
        if !arrival.active.is_empty() && node.kind() == NodeKind::Element {
            // If somebody has the node, it needs all of its content.
            node.keep_if_shared();
            open.push((node.read_children(), arrival.active));
        }
        Ok(false)
    }

    /// Passes on a node and its attributes, as far as they are selected.
    fn emit(&mut self, plan: &Plan<'_>, node: &Node, arrival: &Arrival, stop: Stop<'_, 'a>) -> Result<bool> {
        if plan.select.selects(arrival.reached) {
            // The content can be read once. If other nodes are looked for in it,
            // what is done with this one has to find it in memory.
            let done = if arrival.active.is_empty() || plan.outermost {
                stop(self, node)?
            } else if plan.keeps {
                node.keep();
                stop(self, node)?
            } else {
                self.without_reading(|ev| stop(ev, node))?
            };
            if done {
                return Ok(true);
            }
            if plan.outermost {
                return Ok(false);
            }
        }
        if arrival.attributes.is_empty() {
            return Ok(false);
        }
        let mut reached: Vec<(Node, u64)> = Vec::new();
        for (path, step) in &arrival.attributes {
            let Some(step) = plan.paths.get(*path).and_then(|p| p.steps.get(*step)) else { continue };
            let counts = counts_for(step);
            for attribute in node.axis_within(step.axis, self.env.budget)? {
                self.spend(1)?;
                if !self.passes(step, &attribute, counts.as_ref())? {
                    continue;
                }
                let bit = 1_u64 << path;
                match reached.iter_mut().find(|(known, _)| *known == attribute) {
                    Some((_, bits)) => *bits |= bit,
                    None => reached.push((attribute, bit)),
                }
            }
        }
        reached.sort_by(|(a, _), (b, _)| a.cmp(b));
        for (attribute, bits) in reached {
            if plan.select.selects(bits) && stop(self, &attribute)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Tries the steps on a node. Those that are over are removed.
    fn arrival(&mut self, plan: &Plan<'_>, node: &Node, active: &mut Vec<Active>) -> Result<Arrival> {
        let mut arrival = Arrival::default();
        for a in active.iter() {
            let Some(step) = plan.paths.get(a.path).and_then(|p| p.steps.get(a.step)) else { continue };
            if self.passes(step, node, a.counts.as_ref())? {
                self.arrive(plan, node, a.path, a.step + 1, &mut arrival)?;
            }
            if step.axis != Axis::Child && !step.is_over(a.counts.as_ref()) {
                activate(&mut arrival.active, a.clone());
            }
        }
        active.retain(|a| {
            let step = plan.paths.get(a.path).and_then(|p| p.steps.get(a.step));
            step.is_some_and(|step| !step.is_over(a.counts.as_ref()))
        });
        Ok(arrival)
    }

    /// The node is where a step of a path starts.
    fn arrive(&mut self, plan: &Plan<'_>, node: &Node, path: usize, step: usize, arrival: &mut Arrival) -> Result<()> {
        let Some(steps) = plan.paths.get(path).map(|p| &p.steps) else { return Ok(()) };
        // Steps that stay where they are.
        let mut step = step;
        loop {
            let Some(next) = steps.get(step) else {
                arrival.reached |= 1_u64 << path;
                return Ok(());
            };
            match next.axis {
                Axis::Attribute | Axis::Namespace => {
                    arrival.attributes.push((path, step));
                    return Ok(());
                }
                Axis::SelfAxis => {
                    if !self.passes(next, node, counts_for(next).as_ref())? {
                        return Ok(());
                    }
                }
                Axis::DescendantOrSelf => {
                    let counts = counts_for(next);
                    let passes = self.passes(next, node, counts.as_ref())?;
                    if !next.is_over(counts.as_ref()) {
                        activate(&mut arrival.active, Active { path, step, counts });
                    }
                    if !passes {
                        return Ok(());
                    }
                }
                _ => {
                    activate(&mut arrival.active, Active { path, step, counts: counts_for(next) });
                    return Ok(());
                }
            }
            step += 1;
        }
    }

    /// Whether a step selects a node on its axis.
    fn passes(&mut self, step: &Step<'_>, node: &Node, counts: Option<&Counts>) -> Result<bool> {
        if !matches(step.test, step.axis, node) {
            return Ok(false);
        }
        for (i, predicate) in step.predicates.iter().enumerate() {
            let position = counts.map_or(1, |counts| {
                counts.borrow_mut().get_mut(i).map_or(1, |count| {
                    *count += 1;
                    *count
                })
            });
            let focus = Focus { item: Item::Node(node.clone()), position, size: position };
            let holds = self.without_reading(|ev| match step.positional {
                true => ev.holds(predicate, &focus),
                false => ev.ebv(predicate, Some(&focus)),
            })?;
            if !holds {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The value of a step, path or set operation, where the content of nodes may
    /// be read.
    #[inline(never)]
    pub(super) fn eval_or_read(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        let mut out = Vec::new();
        let read = self.read_path(ir, focus, &mut |ev, node| {
            out.push(Item::Node(node.clone()));
            ev.check_length(out.len()).map(|()| false)
        })?;
        if read.is_some() {
            return Ok(Sequence::from_vec(out));
        }
        let reads = self.reads(ir, focus)?;
        match &ir.kind {
            IrKind::Path { lhs, rhs } if reads && !reads_size(rhs) => self.map_nodes(lhs, rhs, focus),
            IrKind::Path { lhs, rhs } => self.path(lhs, rhs, focus),
            IrKind::Step { axis, test, predicates, key } => self.step(*axis, test, predicates, key.as_ref(), focus),
            // Both operands may need the same content, also through conditions and functions.
            IrKind::Set(op, a, b) if self.may_read() => self.without_reading(|ev| ev.set(*op, a, b, focus)),
            IrKind::Set(op, a, b) => self.set(*op, a, b, focus),
            _ => self.eval(ir, focus),
        }
    }

    /// The value of `E1/E2`, where `E1` reads.
    fn map_nodes(&mut self, lhs: &Ir, rhs: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        let (mut nodes, mut others) = (Vec::new(), Vec::new());
        self.visit_nodes(lhs, focus, &mut |ev, f| {
            let value = ev.eval(rhs, Some(&f))?;
            ev.spend(value.len())?;
            for item in value.iter() {
                match item {
                    Item::Node(n) => nodes.push(n.clone()),
                    other => others.push(other.clone()),
                }
            }
            ev.check_length(nodes.len() + others.len()).map(|()| false)
        })?;
        match (nodes.is_empty(), others.is_empty()) {
            (_, true) => Ok(Sequence::from_vec(document_order(nodes))),
            (true, false) => Ok(Sequence::from_vec(others)),
            (false, false) => Err(mixed()),
        }
    }

    /// Visits the nodes on the left of a `/`, whose content is read, with the
    /// focus for the right.
    fn visit_nodes(
        &mut self,
        lhs: &Ir,
        focus: Option<&Focus>,
        visit: &mut dyn FnMut(&mut Self, Focus) -> Result<bool>,
    ) -> Result<bool> {
        let mut position = 0;
        self.visit_items(lhs, focus, &mut |ev, item| {
            if item.as_node().is_none() {
                return Err(Error::new("XPTY0019", "the left-hand side of '/' must contain only nodes"));
            }
            position += 1;
            visit(ev, Focus { item, position, size: position })
        })
    }

    /// Visits the items of steps, of paths that start with them and of functions
    /// of them, whose nodes are read. `None` if the expression is another one.
    #[inline(never)]
    pub(super) fn visit_reading(
        &mut self,
        ir: &Ir,
        focus: Option<&Focus>,
        stop: &mut dyn FnMut(&mut Self, Item) -> Result<bool>,
    ) -> Result<Option<bool>> {
        if !self.reads(ir, focus)? {
            return Ok(None);
        }
        let outer = std::mem::replace(&mut self.passing, true);
        let result = self.visit_passing(ir, focus, stop);
        self.passing = outer;
        result
    }

    /// Visits the items of an expression like [`visit_items`](Self::visit_items). Each
    /// comes with what is shared with others who want the content of the same node.
    pub(crate) fn visit_joined(
        &mut self,
        ir: &Ir,
        focus: Option<&Focus>,
        stop: &mut dyn FnMut(&mut Self, Item, Joining<'_>) -> Result<bool>,
    ) -> Result<bool> {
        let plan = match &ir.unkept().kind {
            IrKind::Step { .. }
            | IrKind::Path { .. }
            | IrKind::Set(..)
            | IrKind::Call { .. }
            | IrKind::Filter { .. } => self.plan(ir, focus).map_err(|e| e.with_span(ir.span))?,
            _ => None,
        };
        let Some((plan, origin)) = plan.filter(|(_, origin)| self.join.joins(origin)) else {
            // What is shared is still there if the expression does not read.
            return self.visit_items(ir, focus, &mut |ev, item| {
                let mut join = std::mem::take(&mut ev.join);
                let result = stop(ev, item, join.lend());
                ev.join = join;
                result
            });
        };
        self.enter(ir)?;
        let outer = std::mem::replace(&mut self.passing, true);
        let result = self.env.budget.spend(1).and_then(|()| {
            self.read_joined(&plan, &origin, &mut |ev, node, join| stop(ev, Item::Node(node.clone()), join))
        });
        self.passing = outer;
        self.depth -= 1;
        result.map_err(|e| e.with_span(ir.span))
    }

    fn visit_passing(
        &mut self,
        ir: &Ir,
        focus: Option<&Focus>,
        stop: &mut dyn FnMut(&mut Self, Item) -> Result<bool>,
    ) -> Result<Option<bool>> {
        let read = self.read_path(ir, focus, &mut |ev, node| stop(ev, Item::Node(node.clone())))?;
        if read.is_some() {
            return Ok(read);
        }
        match &ir.kind {
            IrKind::Call { function, args } if is_itemwise(function) => {
                let [arg] = args.as_slice() else { return Ok(None) };
                let visited = self.visit_items(arg, focus, &mut |ev, item| {
                    let values = ev.convert_arguments(function, vec![Sequence::one(item)], &[arg.span])?;
                    for item in ev.invoke_builtin(function, &values, focus)?.iter() {
                        if stop(ev, item.clone())? {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                });
                visited.map(Some)
            }
            IrKind::Path { lhs, rhs } if !reads_size(rhs) && stays_in_order(rhs) => {
                let mut order = InOrder::default();
                let mut kept = Vec::new();
                let mut tree = None;
                let stopped = self.visit_nodes(lhs, focus, &mut |ev, f| {
                    // A copy is in memory, and one of its nodes can be in another one: what is found in it is sorted.
                    let copy = f.item.as_node().filter(|node| !node.is_streamed()).map(|node| node.identity().0);
                    if tree != copy && order.visit_all(ev, std::mem::take(&mut kept), stop)? {
                        return Ok(true);
                    }
                    tree = copy;
                    ev.visit_items(rhs, Some(&f), &mut |ev, item| match item {
                        Item::Node(node) if copy.is_some() => {
                            kept.push(node);
                            ev.check_length(kept.len()).map(|()| false)
                        }
                        item => order.visit(ev, item, stop),
                    })
                })?;
                Ok(Some(stopped || order.visit_all(self, kept, stop)?))
            }
            _ => Ok(None),
        }
    }

    /// The atomized value of an expression that reads: nodes do not stay.
    #[inline(never)]
    pub(super) fn eval_atoms(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        let mut out = Vec::new();
        self.visit_items(ir, focus, &mut |ev, item| {
            for atom in ev.atomize(&Sequence::one(item))? {
                out.push(Item::Atomic(atom));
            }
            ev.check_length(out.len()).map(|()| false)
        })?;
        Ok(Sequence::from_vec(out))
    }

    /// Whether something holds for a part of the atomized items of an expression
    /// that reads. What follows is not read then.
    #[inline(never)]
    pub(super) fn compare_reading(
        &mut self,
        ir: &Ir,
        focus: Option<&Focus>,
        holds: &mut dyn FnMut(&mut Self, &Sequence) -> Result<bool>,
    ) -> Result<bool> {
        let mut values: Vec<Item> = Vec::new();
        let found = self.visit_items(ir, focus, &mut |ev, item| {
            values.extend(ev.atomize(&Sequence::one(item))?.into_iter().map(Item::Atomic));
            Ok(values.len() >= CHUNK && holds(ev, &Sequence::from_vec(std::mem::take(&mut values)))?)
        })?;
        Ok(found || !values.is_empty() && holds(self, &Sequence::from_vec(values))?)
    }

    /// The value for an operand or argument that is atomized.
    pub(super) fn eval_operand(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        if self.may_read() { self.eval_atoms(ir, focus) } else { self.eval(ir, focus) }
    }

    /// The value of `fn:sum`, `fn:min`, `fn:max` or `fn:avg` of an expression
    /// that reads, without having all the values at the same time.
    #[inline(never)]
    pub(super) fn aggregate(
        &mut self,
        function: &Arc<FunctionDefinition>,
        arg: &Ir,
        focus: Option<&Focus>,
    ) -> Result<Option<Sequence>> {
        let averages = match function.name().local_name() {
            "sum" | "min" | "max" => false,
            "avg" => true,
            _ => return Ok(None),
        };
        let function = match averages {
            false => Arc::clone(function),
            true => match self.builtin("sum", 1) {
                Some(sum) => sum,
                None => return Ok(None),
            },
        };
        let mut values: Vec<Item> = Vec::new();
        let mut count = 0_usize;
        let fold = |ev: &mut Self, values: &mut Vec<Item>| -> Result<Sequence> {
            let value = Sequence::from_vec(std::mem::take(values));
            let converted = ev.convert_arguments(&function, vec![value], &[arg.span])?;
            ev.invoke_builtin(&function, &converted, focus)
        };
        self.visit_items(arg, focus, &mut |ev, item| {
            for atom in ev.atomize(&Sequence::one(item))? {
                count += 1;
                values.push(Item::Atomic(atom));
            }
            if values.len() >= CHUNK {
                let part = fold(ev, &mut values)?;
                values.extend(part.iter().cloned());
            }
            Ok(false)
        })?;
        if !averages {
            return fold(self, &mut values).map(Some);
        }
        if count == 0 {
            return Ok(Some(Sequence::empty()));
        }
        let sum = fold(self, &mut values)?;
        let Some(sum) = self.single_atomic(sum, "fn:avg")? else { return Ok(Some(Sequence::empty())) };
        let timezone = self.env.implicit_timezone;
        let divide = nimloth_xdm::atomic::ArithmeticOp::Divide;
        nimloth_xdm::atomic::arithmetic(divide, &sum, &AtomicValue::from(count), timezone).map(|v| Some(v.into()))
    }

    fn builtin(&self, name: &str, arity: usize) -> Option<Arc<FunctionDefinition>> {
        let name = nimloth_xdm::QName::new(Some(nimloth_xdm::namespaces::FN), name);
        self.stat.functions.lookup(&name, arity)
    }
}

/// The items of a path whose nodes do not stay, which come in their order.
#[derive(Default)]
struct InOrder {
    last: Option<(u64, u32, u32)>,
    has_atoms: bool,
}

impl InOrder {
    fn visit<'a>(&mut self, ev: &mut Evaluator<'a>, item: Item, stop: StopItem<'_, 'a>) -> Result<bool> {
        if let Some(node) = item.as_node() {
            // The node itself must not stay.
            let place = node.identity();
            if self.last == Some(place) {
                return Ok(false);
            }
            if self.last.is_some_and(|last| last > place) {
                return Err(Error::unsupported("the nodes of a streamed path are not in document order"));
            }
            self.last = Some(place);
        }
        self.has_atoms |= item.as_node().is_none();
        if self.has_atoms && self.last.is_some() {
            return Err(mixed());
        }
        stop(ev, item)
    }

    /// The same for nodes of one tree that are not sorted.
    fn visit_all<'a>(&mut self, ev: &mut Evaluator<'a>, nodes: Vec<Node>, stop: StopItem<'_, 'a>) -> Result<bool> {
        for item in document_order(nodes) {
            if self.visit(ev, item, stop)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn is_unread(focus: Option<&Focus>) -> bool {
    focus.and_then(|f| f.item.as_node()).is_some_and(Node::is_unread)
}

fn is_standard(function: &FunctionDefinition, names: &[&str]) -> bool {
    let name = function.name();
    name.namespace() == Some(nimloth_xdm::namespaces::FN) && names.contains(&name.local_name())
}

/// Functions that can be called for each item of their argument.
fn is_itemwise(function: &FunctionDefinition) -> bool {
    is_standard(function, &["copy-of", "snapshot", "data"])
}

/// Functions whose result comes from their first argument item by item.
fn goes_through(function: &FunctionDefinition) -> bool {
    is_itemwise(function) || is_standard(function, &["outermost"])
}

/// Whether an argument is atomized, so that nodes need not stay.
pub(super) fn takes_atoms(function: &FunctionDefinition, index: usize) -> bool {
    let ty = function.signature().param_type(index).and_then(|ty| ty.item.as_ref());
    matches!(ty, Some(ItemType::Atomic(_) | ItemType::Numeric)) || is_standard(function, &["data"])
}

/// Whether the results of `E1/E2` are in order if those of `E1` are, as far as
/// that can be known: nodes below those of `E1`, copies and atomic values.
fn stays_in_order(rhs: &Ir) -> bool {
    use crate::compile::types::ItemKind;
    if matches!(rhs.ty.item, ItemKind::Atomic(_) | ItemKind::Numeric | ItemKind::AnyAtomic) {
        return true;
    }
    match &rhs.unkept().kind {
        IrKind::ContextItem => true,
        IrKind::Step { axis, .. } => {
            matches!(axis, Axis::Child | Axis::Descendant | Axis::DescendantOrSelf | Axis::SelfAxis | Axis::Attribute)
        }
        IrKind::Filter { base, .. } => stays_in_order(base),
        IrKind::Path { lhs, rhs } => stays_in_order(lhs) && stays_in_order(rhs),
        IrKind::Call { function, .. } => is_itemwise(function),
        _ => false,
    }
}

fn mixed() -> Error {
    Error::new("XPTY0018", "the result of a path step mixes nodes and atomic values")
}

fn counts_for(step: &Step<'_>) -> Option<Counts> {
    step.positional.then(|| Rc::new(RefCell::new(vec![0; step.predicates.len()])))
}

/// Adds a step, once unless positions matter.
fn activate(active: &mut Vec<Active>, new: Active) {
    if new.counts.is_some() || !active.iter().any(|a| (a.path, a.step) == (new.path, new.step)) {
        active.push(new);
    }
}
