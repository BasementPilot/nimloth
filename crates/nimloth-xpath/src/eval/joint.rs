//! Reading the content of a node once for several branches that all need it
//! (ADR 0031).
//!
//! A [`Branch`] runs up to the place where it goes through the content. There it
//! does not read, but says what it is looking for, as a [`Listener`], and starts the
//! next branch, on top of itself on the stack. The last branch that gets there
//! reads for all of them, and calls each listener with the nodes that it wants.
//! Then the branches end, in the opposite order.
//!
//! If several of them want the same node, the same happens again with its
//! content. So nothing has to be in memory, whatever the branches have in common.
//!
//! A branch that needs the content in another way reads it on its own, and the
//! document goes back for the others, as [`Again`] describes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use nimloth_xdm::node::{Again, Children};
use nimloth_xdm::{Error, Item, Node, Result};

use super::Documents;

/// How many branches wait for the same content at most.
const MAX_WAITING: usize = 64;

/// What a listener makes of a node.
pub(crate) struct Interest {
    /// Whether it takes the node.
    pub takes: bool,
    /// Whether it looks for other nodes in there.
    pub inside: bool,
    /// Whether it wants to see the attributes.
    pub attributes: bool,
}

/// Someone who looks for nodes in content that is read.
pub(crate) trait Listener {
    /// A node comes: first the one whose content is read, then others in the
    /// levels that were entered.
    fn arrive(&mut self, node: &Node) -> Result<Interest>;
    /// Uses the node that came last, and its attributes. `join` is for the content, if
    /// others want it as well. Returns whether nothing else is wanted.
    fn take(&mut self, node: &Node, join: Joining<'_>) -> Result<bool>;
    /// The children of the node that came last follow.
    fn enter(&mut self);
    /// There are no more children, or nobody looks at them.
    fn leave(&mut self);
    /// Whether no other child can be of interest.
    fn is_idle(&self) -> bool;
}

/// Where to say that the content of a node is wanted which is read for several
/// branches.
pub(crate) trait Join {
    /// Whether the content of this node is read here.
    fn joins(&self, node: &Node) -> bool;
    /// Reads the content, for others as well.
    fn read(&mut self, listener: &mut dyn Listener, node: &Node) -> Result<()>;
}

/// The content that a branch shares with others, if there is any.
#[derive(Default)]
pub struct Joining<'j>(Option<&'j mut (dyn Join + 'j)>);

impl<'j> Joining<'j> {
    /// Nothing is shared.
    pub const fn alone() -> Self {
        Self(None)
    }

    /// The same for a part of the work.
    pub fn lend(&mut self) -> Joining<'_> {
        Joining(self.0.as_mut().map(|join| &mut **join as &mut (dyn Join + '_)))
    }

    /// The same if it is for the content of this node.
    pub(crate) fn at(self, node: &Node) -> Option<&'j mut (dyn Join + 'j)> {
        self.0.filter(|join| join.joins(node))
    }

    pub(crate) fn joins(&self, node: &Node) -> bool {
        self.0.as_ref().is_some_and(|join| join.joins(node))
    }

    /// Visits the children of a node whose content is read here, with their
    /// positions. Returns `None` if it is read elsewhere.
    ///
    /// # Errors
    ///
    /// Those of the document, and those of `visit`.
    pub fn children(
        self,
        node: &Node,
        visit: &mut dyn FnMut(Node, usize, Joining<'_>) -> Result<()>,
    ) -> Option<Result<()>> {
        let join = self.at(node)?;
        Some(join.read(&mut EveryChild { visit, position: 0, started: false }, node))
    }
}

impl std::fmt::Debug for Joining<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Joining").field(&self.0.is_some()).finish()
    }
}

/// Takes all children.
struct EveryChild<'v> {
    visit: &'v mut dyn FnMut(Node, usize, Joining<'_>) -> Result<()>,
    position: usize,
    started: bool,
}

impl Listener for EveryChild<'_> {
    fn arrive(&mut self, _: &Node) -> Result<Interest> {
        let is_child = std::mem::replace(&mut self.started, true);
        self.position += usize::from(is_child);
        Ok(Interest { takes: is_child, inside: !is_child, attributes: false })
    }

    fn take(&mut self, node: &Node, join: Joining<'_>) -> Result<bool> {
        (self.visit)(node.clone(), self.position, join)?;
        Ok(false)
    }

    fn enter(&mut self) {}

    fn leave(&mut self) {}

    fn is_idle(&self) -> bool {
        false
    }
}

/// Work that may go through content that others need as well.
pub struct Branch<'b> {
    work: Box<dyn FnMut(Joining<'_>) -> Result<()> + 'b>,
    gave_up: Option<Rc<Cell<bool>>>,
}

impl<'b> Branch<'b> {
    /// The work gets what it shares with the others, and passes that on to where
    /// it reads. An error ends all branches, unless `gave_up` is true then:
    /// the others go on without this one.
    pub fn new(work: impl FnMut(Joining<'_>) -> Result<()> + 'b, gave_up: Option<Rc<Cell<bool>>>) -> Self {
        Self { work: Box::new(work), gave_up }
    }
}

impl std::fmt::Debug for Branch<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Branch").field("gave_up", &self.gave_up).finish_non_exhaustive()
    }
}

/// How a listener fares.
struct State {
    gave_up: Option<Rc<Cell<bool>>>,
    /// Whether it is already inside of the node whose content is read.
    inside: bool,
    /// Whether the content was read.
    heard: bool,
    /// Whether it wants nothing more.
    done: bool,
    failed: Option<Error>,
}

impl State {
    fn new(gave_up: Option<Rc<Cell<bool>>>, inside: bool) -> Self {
        Self { gave_up, inside, heard: false, done: false, failed: None }
    }
}

fn gave_up(flag: &Option<Rc<Cell<bool>>>) -> bool {
    flag.as_ref().is_some_and(|f| f.get())
}

/// A listener while the content is read.
struct Seat<'s> {
    listener: &'s mut (dyn Listener + 's),
    state: &'s mut State,
}

/// The listeners that wait, each on the stack of its branch.
trait Waiting {
    fn collect<'s>(&'s mut self, into: &mut Vec<Seat<'s>>);
}

struct Link<'w> {
    listener: &'w mut (dyn Listener + 'w),
    state: State,
    before: Option<&'w mut (dyn Waiting + 'w)>,
}

impl Waiting for Link<'_> {
    fn collect<'s>(&'s mut self, into: &mut Vec<Seat<'s>>) {
        if let Some(before) = &mut self.before {
            before.collect(into);
        }
        into.push(Seat { listener: &mut *self.listener, state: &mut self.state });
    }
}

/// Listeners that are inside of the node.
struct Inside<'w>(Vec<(&'w mut (dyn Listener + 'w), State)>);

impl Waiting for Inside<'_> {
    fn collect<'s>(&'s mut self, into: &mut Vec<Seat<'s>>) {
        into.extend(self.0.iter_mut().map(|(listener, state)| Seat { listener: &mut **listener, state }));
    }
}

/// What the reader of a document has to do besides reading.
#[derive(Clone, Copy)]
struct Surroundings<'c> {
    documents: &'c Documents,
    /// Gets every node.
    watch: &'c dyn Fn(&Node, bool) -> Result<()>,
    /// Whether there is little left of the stack, so that no more branches can wait.
    is_tight: &'c dyn Fn() -> bool,
}

/// Several branches that may need the same content of streamed documents.
pub struct Together<'c> {
    around: Surroundings<'c>,
    marks: Vec<Again>,
    /// How many branches there are, and how many of them were started.
    total: Cell<usize>,
    started: Cell<usize>,
    /// Whether some of them may give up, so that the content is needed again.
    may_give_up: Cell<bool>,
    /// Whether the branches got the node from a reader that goes on after it.
    nested: bool,
    /// The node whose content the waiting branches want.
    wanted: RefCell<Option<Node>>,
    cancelled: Cell<bool>,
    /// The first error, with the number of the branch if it is that of one.
    error: RefCell<Option<(Option<usize>, Error)>>,
    /// Branches that gave up.
    left: RefCell<Vec<(usize, Error)>>,
}

impl std::fmt::Debug for Together<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Together").field("marks", &self.marks).field("started", &self.started).finish_non_exhaustive()
    }
}

impl Documents {
    /// Prepares for several branches that may all need the same content. `watch`
    /// gets every node, and `is_tight` says whether there is little left of the
    /// stack.
    ///
    /// # Errors
    ///
    /// Those of the documents.
    pub fn together<'c>(
        &'c self,
        watch: &'c dyn Fn(&Node, bool) -> Result<()>,
        is_tight: &'c dyn Fn() -> bool,
    ) -> Result<Together<'c>> {
        let mut marks = Vec::new();
        if self.may_read() {
            for stream in self.open_streams().iter() {
                marks.extend(stream.mark()?);
            }
        }
        Ok(Together::new(Surroundings { documents: self, watch, is_tight }, marks, false))
    }
}

impl<'c> Together<'c> {
    fn new(around: Surroundings<'c>, marks: Vec<Again>, nested: bool) -> Self {
        Self {
            around,
            marks,
            total: Cell::new(0),
            started: Cell::new(0),
            may_give_up: Cell::new(false),
            nested,
            wanted: RefCell::new(None),
            cancelled: Cell::new(false),
            error: RefCell::new(None),
            left: RefCell::new(Vec::new()),
        }
    }

    /// Whether the documents can be read again without being remembered, so that
    /// branches can give up and do their work later, [`Together::again`].
    pub fn can_resume(&self) -> bool {
        self.marks.iter().all(Again::can_resume)
    }

    /// Runs all branches.
    ///
    /// # Errors
    ///
    /// Those of the documents, and those of branches that did not give up.
    pub fn run(&self, branches: &mut [Branch<'_>]) -> Result<()> {
        self.run_with(branches, None);
        self.error.take().map_or(Ok(()), |(_, error)| Err(error))
    }

    /// Goes back to where the content starts, for something else that needs it
    /// alone; `last` if nothing follows.
    ///
    /// # Errors
    ///
    /// Those of the documents.
    pub fn again(&self, last: bool) -> Result<()> {
        self.marks.iter().try_for_each(|mark| mark.next_branch(last, &mut |node, left| (self.around.watch)(node, left)))
    }

    /// Runs the branches, with listeners that already wait inside of a node, whose
    /// content may be in memory by now. Returns their states.
    fn run_with(&self, branches: &mut [Branch<'_>], inside: Option<(Inside<'_>, &Node)>) -> Vec<State> {
        self.total.set(branches.len());
        self.may_give_up.set(branches.iter().any(|b| b.gave_up.is_some()));
        let mut states = Vec::new();
        if let Some((mut inside, node)) = inside.filter(|(inside, _)| !inside.0.is_empty()) {
            let waiting = inside.0.len();
            self.start(branches, 0, Some(&mut inside), waiting);
            let heard = inside.0.iter().any(|(_, state)| state.heard);
            if !heard {
                self.listen(&mut inside, node);
            }
            states = inside.0.into_iter().map(|(_, state)| state).collect();
        }
        let first = self.started.get();
        self.start(branches.get_mut(first..).unwrap_or_default(), first, None, 0);
        states
    }

    /// Starts branches while `before` waits, which are `waiting` listeners, until
    /// the content was read. The first in `branches` has the number `first`.
    fn start(
        &self,
        branches: &mut [Branch<'_>],
        first: usize,
        mut before: Option<&mut (dyn Waiting + '_)>,
        waiting: usize,
    ) {
        loop {
            if waiting == 0 {
                self.wanted.replace(None);
            }
            let number = self.started.get();
            // Somebody read for those who wait, and another round has begun.
            if self.cancelled.get() || waiting > 0 && self.was_read(&mut before) {
                return;
            }
            if waiting > 0 && (waiting >= MAX_WAITING || (self.around.is_tight)()) {
                return;
            }
            let Some((branch, others)) = branches.get_mut(number - first..).and_then(|b| b.split_first_mut()) else {
                return;
            };
            self.started.set(number + 1);
            let is_last = number + 1 == self.total.get() && waiting == 0 && !self.may_give_up.get();
            if let Err(error) = self.again(is_last) {
                self.fail(None, error);
                return;
            }
            let holders = self.marks.first().map_or(0, |mark| mark.node().holders());
            let before = before.as_mut().map(|b| &mut **b as &mut (dyn Waiting + '_));
            let mut place = Place {
                together: self,
                branches: others,
                number: number + 1,
                gave_up: branch.gave_up.clone(),
                before,
                waiting,
                used: false,
                stopped: false,
            };
            let result = (branch.work)(Joining(Some(&mut place)));
            let (used, stopped) = (place.used, place.stopped);
            match result {
                Ok(()) => {}
                Err(error) if gave_up(&branch.gave_up) => self.left.borrow_mut().push((number, error)),
                Err(_) if stopped => {}
                Err(error) => self.fail(Some(number), error),
            }
            if let (true, false, Some(mark)) = (self.nested, used, self.marks.first()) {
                // Who has the node now needs all of its content.
                mark.node().keep_for_others(holders);
            }
        }
    }

    fn was_read(&self, waiting: &mut Option<&mut (dyn Waiting + '_)>) -> bool {
        let mut seats = Vec::new();
        if let Some(waiting) = waiting {
            waiting.collect(&mut seats);
        }
        seats.last().is_some_and(|seat| seat.state.heard)
    }

    fn fail(&self, branch: Option<usize>, error: Error) {
        self.cancelled.set(true);
        self.error.borrow_mut().get_or_insert((branch, error));
    }

    /// Reads the content of a node for all who wait.
    fn listen(&self, waiting: &mut dyn Waiting, node: &Node) {
        let is_last = self.started.get() == self.total.get() && !self.may_give_up.get();
        let mut seats = Vec::new();
        waiting.collect(&mut seats);
        seats.iter_mut().for_each(|seat| seat.state.heard = true);
        let read = self.again(is_last).and_then(|()| self.read(&mut seats, node));
        if let Err(error) = read {
            self.fail(None, error);
        }
    }

    /// The errors are those of the document. Those of listeners are in their states.
    fn read(&self, seats: &mut [Seat<'_>], node: &Node) -> Result<()> {
        let mut levels: Vec<(Children, u64)> = Vec::new();
        let everybody = (0..seats.len()).fold(0, |bits, i| bits | 1_u64.checked_shl(i as u32).unwrap_or(0));
        let inside = self.visit(seats, everybody, node)?;
        if inside != 0 {
            levels.push((node.read_children(), inside));
        }
        while let Some((children, who)) = levels.last_mut() {
            if self.cancelled.get() {
                return Ok(());
            }
            let who = *who;
            let listening = places(who)
                .filter(|i| seats.get(*i).is_some_and(|s| !s.state.done && !s.listener.is_idle()))
                .fold(0, |bits, i| bits | 1 << i);
            let next = match listening {
                0 => None,
                _ => children.next(&mut |node, left| (self.around.watch)(node, left))?,
            };
            let Some(node) = next else {
                each(seats, who, |seat| seat.listener.leave());
                levels.pop();
                continue;
            };
            let inside = self.visit(seats, listening, &node)?;
            if inside != 0 {
                levels.push((node.read_children(), inside));
            }
        }
        Ok(())
    }

    /// A node for some listeners. Returns those who look for others inside of it,
    /// unless its content was read already.
    fn visit(&self, seats: &mut [Seat<'_>], who: u64, node: &Node) -> Result<u64> {
        let holders = node.holders();
        let (mut came, mut takes, mut inside) = (0_u64, 0_u64, 0_u64);
        for i in places(who) {
            let Some(seat) = seats.get_mut(i) else { continue };
            if std::mem::take(&mut seat.state.inside) {
                inside |= 1 << i;
                continue;
            }
            match seat.listener.arrive(node) {
                Ok(interest) => {
                    came |= u64::from(interest.takes || interest.attributes) << i;
                    takes |= u64::from(interest.takes) << i;
                    inside |= u64::from(interest.inside) << i;
                }
                Err(error) => self.failed(seat, error),
            }
        }
        // Those who look inside as well take the node without its content.
        let takes = takes & !inside;
        let shared = if (takes | inside).count_ones() > 1 && node.is_unread() { takes } else { 0 };
        for i in places(came & !shared) {
            if self.cancelled.get() {
                return Ok(0);
            }
            let Some(seat) = seats.get_mut(i) else { continue };
            match seat.listener.take(node, Joining::alone()) {
                Ok(done) => seat.state.done |= done,
                Err(error) => self.failed(seat, error),
            }
        }
        if self.cancelled.get() || (shared | inside) == 0 {
            return Ok(0);
        }
        // Who has the node now needs all of its content.
        node.keep_for_others(holders);
        if shared == 0 {
            let inside = places(inside).filter(|i| seats.get(*i).is_some_and(|s| !s.state.done));
            let inside = inside.fold(0, |bits, i| bits | 1 << i);
            each(seats, inside, |seat| seat.listener.enter());
            return Ok(inside);
        }
        self.share(seats, shared, inside, node)?;
        Ok(0)
    }

    /// Several want the content of the same node.
    #[inline(never)]
    fn share(&self, seats: &mut [Seat<'_>], takes: u64, inside: u64, node: &Node) -> Result<()> {
        let mut marks = Vec::new();
        for stream in self.around.documents.open_streams().iter().filter(|s| s.reads(node)) {
            marks.extend(stream.mark()?);
        }
        let together = Together::new(self.around, marks, true);
        let (mut branches, mut numbers) = (Vec::new(), Vec::new());
        let (mut within, mut states) = (Vec::new(), Vec::new());
        for (i, seat) in seats.iter_mut().enumerate() {
            let Seat { listener, state } = seat;
            let gave_up = state.gave_up.clone();
            if takes & 1 << i != 0 {
                let done = &mut state.done;
                let take = move |join: Joining<'_>| {
                    *done |= listener.take(node, join)?;
                    Ok(())
                };
                branches.push(Branch::new(take, gave_up));
                numbers.push(i);
            } else if inside & 1 << i != 0 && !state.done {
                within.push((&mut **listener as &mut (dyn Listener + '_), State::new(gave_up, true)));
                states.push(i);
            }
        }
        let after = together.run_with(&mut branches, Some((Inside(within), node)));
        drop(branches);
        for (i, after) in states.into_iter().zip(after) {
            let Some(seat) = seats.get_mut(i) else { continue };
            seat.state.done |= after.done;
            if let Some(error) = after.failed {
                self.failed(seat, error);
            }
        }
        for (branch, error) in together.left.take() {
            if let Some(seat) = numbers.get(branch).and_then(|i| seats.get_mut(*i)) {
                self.failed(seat, error);
            }
        }
        match together.error.take() {
            Some((Some(branch), error)) => {
                if let Some(seat) = numbers.get(branch).and_then(|i| seats.get_mut(*i)) {
                    self.failed(seat, error);
                }
                Ok(())
            }
            Some((None, error)) => Err(error),
            None => Ok(()),
        }
    }

    /// A listener has an error, which ends all of them unless it gave up.
    fn failed(&self, seat: &mut Seat<'_>, error: Error) {
        if !gave_up(&seat.state.gave_up) {
            self.cancelled.set(true);
        }
        seat.state.done = true;
        seat.state.failed.get_or_insert(error);
    }
}

/// The places of the bits that are set.
fn places(mut bits: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let place = bits.trailing_zeros() as usize;
        bits &= bits.wrapping_sub(1);
        (place < 64).then_some(place)
    })
}

fn each(seats: &mut [Seat<'_>], who: u64, mut work: impl FnMut(&mut Seat<'_>)) {
    for i in places(who) {
        if let Some(seat) = seats.get_mut(i) {
            work(seat);
        }
    }
}

/// What a branch has to tell where it wants to read.
struct Place<'p, 'c, 'b> {
    together: &'p Together<'c>,
    /// The branches that follow, and the number of the first.
    branches: &'p mut [Branch<'b>],
    number: usize,
    gave_up: Option<Rc<Cell<bool>>>,
    before: Option<&'p mut (dyn Waiting + 'p)>,
    waiting: usize,
    used: bool,
    /// Whether the branch ends because of an error of another one.
    stopped: bool,
}

impl Join for Place<'_, '_, '_> {
    fn joins(&self, node: &Node) -> bool {
        let is_wanted = self.together.wanted.borrow().as_ref().is_none_or(|wanted| wanted == node);
        !self.used && is_wanted && self.together.marks.iter().any(|mark| mark.node() == node) && node.is_unread()
    }

    fn read(&mut self, listener: &mut dyn Listener, node: &Node) -> Result<()> {
        self.used = true;
        let together = self.together;
        together.wanted.borrow_mut().get_or_insert_with(|| node.clone());
        let before = self.before.as_mut().map(|b| &mut **b as &mut (dyn Waiting + '_));
        let mut link = Link { listener, state: State::new(self.gave_up.clone(), false), before };
        together.start(self.branches, self.number, Some(&mut link), self.waiting + 1);
        if !link.state.heard && !together.cancelled.get() {
            together.listen(&mut link, node);
        }
        match link.state.failed {
            Some(error) => Err(error),
            None if together.cancelled.get() => {
                self.stopped = true;
                Err(Error::dynamic_limit("another branch of the same instruction failed"))
            }
            None => Ok(()),
        }
    }
}

/// About how much memory an item takes, as a number of nodes.
pub fn weight(item: &Item) -> usize {
    let mut open = vec![item.clone()];
    let mut sum = 0_usize;
    while let Some(item) = open.pop() {
        sum = sum.saturating_add(match &item {
            Item::Node(node) if node.parent().is_none() => node.document().weight(),
            Item::Atomic(value) => 1 + value.as_str().map_or(0, |s| s.len() / 64),
            _ => 1,
        });
        match item {
            Item::Map(map) => {
                open.extend(map.entries().flat_map(|(_, value)| value.iter().cloned().collect::<Vec<_>>()))
            }
            Item::Array(array) => open.extend(array.members().iter().flat_map(|m| m.iter().cloned())),
            _ => {}
        }
    }
    sum
}
