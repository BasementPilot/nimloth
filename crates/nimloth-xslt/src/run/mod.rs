//! Executing stylesheets: the dynamic context, variables, functions and
//! templates. Instructions are in `exec.rs`.

pub(crate) mod accumulate;
pub(crate) mod candidates;
mod evaluate;
pub(crate) mod exec;
pub(crate) mod fork;
mod group;
pub(crate) mod keys;
mod merge;
mod number;
pub(crate) mod pattern;
mod rules;
pub(crate) mod stream;
pub(crate) mod tree;
pub(crate) mod trees;
pub(crate) mod validate;

use std::any::Any;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use nimloth_functions::{FileKey, FunctionContext, FunctionLibrary, Transformer, convert_argument};
use nimloth_xdm::node::WeakDocument;
use nimloth_xdm::stack::MAX_TAIL_CALLS;
use nimloth_xdm::types::SequenceType;
use nimloth_xdm::{Atoms, Error, ErrorCategory, Item, Node, QName, Result, Sequence, WorkBudget};
use nimloth_xpath::{Focus, Host, Joining, ProgramContext};

use crate::home::HomeCell;
use crate::ir::*;
use crate::loader::is_limit;
use crate::output::{Destination, OutputChange, ResultTree};
use crate::profile::{Key, ProfileKind, Recorder};
use exec::Flow;
use tree::Out;

/// Tunnel parameters.
pub(crate) type Tunnel = Rc<HashMap<QName, Sequence>>;

/// The rule whose template is being executed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CurrentRule {
    pub mode: usize,
    /// The place in the rules of the mode; the number of rules stands for
    /// the built-in one.
    pub index: usize,
}

/// The parts of the dynamic context that XSLT adds (§5.3.4).
#[derive(Clone, Debug, Default)]
pub(crate) struct Dynamic {
    pub rule: Option<CurrentRule>,
    pub mode: Option<usize>,
    pub group: Option<Sequence>,
    pub group_key: Option<Sequence>,
    /// The items of the current merge group, by source.
    pub merge_group: Option<Rc<MergeGroup>>,
    pub merge_key: Option<Sequence>,
    /// The groups of the last matching substring.
    pub regex: Option<Rc<Vec<String>>>,
    pub output_uri: Option<Rc<str>>,
    /// Whether `xsl:result-document` is not permitted.
    pub temporary: bool,
    pub tunnel: Tunnel,
}

#[derive(Debug, Default)]
pub(crate) struct MergeGroup {
    pub sources: Vec<(Option<Arc<str>>, Sequence)>,
}

/// The dynamic context of an instruction.
#[derive(Clone, Default)]
pub(crate) struct Cx {
    pub focus: Option<Focus>,
    pub dynamic: Rc<Dynamic>,
}

impl Cx {
    pub fn item(&self) -> Option<&Item> {
        self.focus.as_ref().map(|f| &f.item)
    }

    /// The context for values that are not output.
    pub fn temporary(&self) -> Cx {
        if self.dynamic.temporary {
            return self.clone();
        }
        self.with(|d| d.temporary = true)
    }

    /// The context without current template rule.
    pub fn without_rule(&self) -> Cx {
        if self.dynamic.rule.is_none() {
            return self.clone();
        }
        self.with(|d| d.rule = None)
    }

    /// The context for sort keys (§6.6.2).
    pub fn for_sorting(&self) -> Cx {
        if self.dynamic.mode.is_none() {
            return self.without_rule();
        }
        self.with(|d| (d.rule, d.mode) = (None, None))
    }

    /// The context for what an instruction calls. One in a streamable
    /// construct does not pass on the current group.
    #[inline(never)]
    pub fn for_call(&self, streamable: bool) -> Cx {
        if !streamable || self.dynamic.group.is_none() && self.dynamic.group_key.is_none() {
            return self.clone();
        }
        self.with(|d| {
            d.group = None;
            d.group_key = None;
        })
    }

    pub fn focused(&self, item: Item, position: usize, size: usize) -> Cx {
        Cx { focus: Some(Focus { item, position, size }), dynamic: Rc::clone(&self.dynamic) }
    }

    /// The context with a change. The copy is large: it is made here, so
    /// that it is not in the frames of those who call each other.
    #[inline(never)]
    pub fn with(&self, change: impl FnOnce(&mut Dynamic)) -> Cx {
        let mut dynamic = Rc::clone(&self.dynamic);
        change(Rc::make_mut(&mut dynamic));
        Cx { focus: self.focus.clone(), dynamic }
    }

    /// The context of functions: without focus, and not for output.
    #[inline(never)]
    pub fn of_function(focus: Option<Focus>) -> Cx {
        Cx { focus, dynamic: Rc::new(Dynamic { temporary: true, ..Dynamic::default() }) }
    }
}

/// The variables of a component being executed, and the content of a streamed
/// document that it shares with other branches.
pub(crate) struct Frame<'f> {
    slots: &'f mut [Sequence],
    join: Cell<Joining<'f>>,
}

impl<'f> Frame<'f> {
    pub fn new(slots: &'f mut [Sequence], join: Joining<'f>) -> Self {
        Self { slots, join: Cell::new(join) }
    }

    /// For something that shares nothing.
    pub fn of(slots: &'f mut [Sequence]) -> Self {
        Self::new(slots, Joining::alone())
    }

    /// The same variables, with other content that is shared.
    pub fn joined<'s>(&'s mut self, join: Joining<'s>) -> Frame<'s> {
        Frame::new(self.slots, join)
    }

    /// Does something that may read what is shared.
    pub fn lend<T>(&self, work: impl FnOnce(Joining<'_>) -> T) -> T {
        let mut join = self.join.take();
        let result = work(join.lend());
        self.join.set(join);
        result
    }
}

impl Deref for Frame<'_> {
    type Target = [Sequence];

    fn deref(&self) -> &[Sequence] {
        self.slots
    }
}

impl DerefMut for Frame<'_> {
    fn deref_mut(&mut self) -> &mut [Sequence] {
        self.slots
    }
}

/// What belongs to an expression that is being evaluated.
struct Situation {
    dynamic: Rc<Dynamic>,
    package: usize,
    branch: Option<Rc<fork::Meter>>,
}

/// Parameters of a call.
#[derive(Clone, Default)]
pub(crate) struct Passed {
    pub plain: Vec<(QName, Sequence)>,
    pub tunnel: Tunnel,
}

/// Names the parameter whose value has another type. An error with a place is one of a call in the value.
fn of_param(error: Error, name: &QName) -> Error {
    match error.is("XTTE0590") && error.origin().is_none() {
        true => Error::new("XTTE0590", format!("the parameter ${}: {}", name.lexical(), error.message())),
        false => error,
    }
}

/// Whether a value that cannot be computed fails in the same way whoever needs it. What depends on itself is only wrong
/// from there, and limits depend on what else there is to do.
fn is_lasting(error: &Error) -> bool {
    !error.is("XTDE0640") && !is_limit(error)
}

#[derive(Clone)]
enum GlobalState {
    New,
    /// Its value is being computed.
    Busy,
    Done(Sequence),
    /// Every use has the same error.
    Failed(Error),
}

/// A message of `xsl:message`.
#[derive(Clone, Debug)]
pub(crate) struct MessageRecord {
    pub content: Node,
    pub code: Option<QName>,
    pub terminate: bool,
}

/// The state of a transformation.
pub(crate) struct Runtime {
    pub program: Arc<Program>,
    /// The package of the stylesheet itself.
    pub main: usize,
    pub xpath: ProgramContext,
    pub parameters: HashMap<QName, Sequence>,
    pub global_item: RefCell<Option<Item>>,
    /// The URI of the principal result.
    pub output_base: Option<String>,
    pub evaluate_enabled: bool,
    pub assertions: bool,
    /// Whether functions that leave the transformation keep their messages to themselves.
    pub silent: bool,
    /// Whether all results become trees, or none.
    pub build_trees: Option<bool>,
    /// The version of HTML if the stylesheet does not say it.
    pub html_version: Option<String>,
    /// For the principal result.
    pub output_change: Option<OutputChange>,
    pub transformer: Arc<crate::function::TransformFunction>,
    /// The context of the expression being evaluated, for the functions of
    /// XSLT.
    pub current: RefCell<Rc<Dynamic>>,
    /// The package of the expression being evaluated.
    package: Cell<usize>,
    globals: RefCell<Vec<GlobalState>>,
    /// A context where everything is absent.
    blank: Rc<Dynamic>,
    counted: RefCell<number::Counted>,
    trees: RefCell<trees::Trees>,
    /// Memory for variables that nobody uses at the moment.
    spare_slots: RefCell<Vec<Vec<Sequence>>>,
    /// The rules for the names of elements that came last.
    named_rules: RefCell<rules::NamedRules>,
    /// What steps of patterns with positions selected last.
    siblings: RefCell<pattern::Siblings>,
    /// The functions for `xsl:evaluate`, by package.
    evaluation_libraries: RefCell<HashMap<usize, Arc<FunctionLibrary>>>,
    pub keys: RefCell<keys::Indexes>,
    pub accumulators: RefCell<accumulate::Computed>,
    calls: RefCell<HashMap<Call, Sequence>>,
    pub messages: RefCell<Vec<MessageRecord>>,
    pub warnings: RefCell<Vec<String>>,
    /// The addresses of patterns with errors, for which there was a warning.
    doubtful: RefCell<HashSet<usize>>,
    /// Whether errors in global variables count where patterns use them.
    strict_variables: bool,
    pub results: RefCell<Vec<ResultTree>>,
    /// Their URIs.
    pub result_uris: RefCell<HashSet<Option<String>>>,
    /// The URIs of results of which a part is written already, also the principal one.
    pub opened: RefCell<HashSet<String>>,
    /// The URIs of documents that were read.
    pub read: RefCell<HashSet<String>>,
    /// Those that were looked up, and what identifies their files.
    pub read_files: RefCell<(HashSet<String>, HashSet<FileKey>)>,
    /// Documents without some of their whitespace, by package.
    pub prepared_documents: PreparedDocuments,
    /// The documents that are being read, the innermost last.
    streams: RefCell<Vec<Rc<stream::Stream>>>,
    /// Where results are written.
    pub destination: Option<Destination>,
    /// See `Transformation::remembered_part_size`.
    pub remembered: usize,
    /// The branch of `xsl:fork` that is being executed, if its result waits.
    branch: RefCell<Option<Rc<fork::Meter>>>,
    /// How many `xsl:try` are being executed.
    pub attempts: Cell<usize>,
    /// How many there were.
    pub streamed: Cell<usize>,
    /// For functions that leave the transformation.
    pub home: HomeCell,
    /// What measures the transformation, if it is asked for.
    pub profile: Option<Recorder>,
}

impl Host for Runtime {
    fn state(self: Rc<Self>) -> Rc<dyn Any> {
        self
    }

    fn transformer(&self, given: Option<Arc<dyn Transformer>>) -> Option<Arc<dyn Transformer>> {
        let own = || Arc::clone(&self.transformer) as Arc<dyn Transformer>;
        Some(given.unwrap_or_else(own))
    }

    fn export(&self, value: Sequence) -> Result<Sequence> {
        Runtime::export(self, value)
    }

    fn begin_call(&self) -> Rc<dyn Any> {
        self.current.replace(Rc::clone(&self.blank))
    }

    fn end_call(&self, state: Rc<dyn Any>) {
        if let Ok(state) = state.downcast() {
            self.current.replace(state);
        }
    }

    fn situation(&self) -> Box<dyn Any> {
        Box::new(Situation {
            dynamic: self.current.borrow().clone(),
            package: self.package.get(),
            branch: self.branch.borrow().clone(),
        })
    }

    fn change_situation(&self, situation: &mut dyn Any) {
        if let Some(situation) = situation.downcast_mut::<Situation>() {
            std::mem::swap(&mut *self.current.borrow_mut(), &mut situation.dynamic);
            situation.package = self.package.replace(situation.package);
            std::mem::swap(&mut *self.branch.borrow_mut(), &mut situation.branch);
        }
    }

    fn watch(self: Rc<Self>, node: &Node, left: bool) -> Result<()> {
        self.watched(node, left)
    }

    fn prepare_document(&self, document: Node) -> Result<Node> {
        if let Some(uri) = document.document_uri() {
            self.reads_text(uri, true)?;
        }
        self.strip(document, self.package.get())
    }

    fn reads_text(&self, uri: &str, has_read: bool) -> Result<()> {
        // What is not there is not read, and can be written later.
        if has_read && !self.read.borrow().contains(uri) {
            self.read.borrow_mut().insert(uri.to_owned());
        }
        match self.opened.borrow().contains(uri) || self.result_uris.borrow().contains(&Some(uri.to_owned())) {
            true => Err(Error::new("XTDE1500", "a document that was written cannot be read")),
            false => Ok(()),
        }
    }
}

/// A function and the arguments of a call.
pub(crate) type Call = (usize, Vec<keys::Atom>);

/// Documents without the whitespace that a package does not want. A function that is called after its
/// transformation finds the same ones.
pub(crate) type PreparedDocuments = Arc<Mutex<Prepared>>;

/// How many documents are remembered before those that are gone are removed.
const MIN_PRUNED: usize = 16;

#[derive(Default)]
pub(crate) struct Prepared {
    /// By the package and the original, which need not stay in memory for this: nobody can ask for one that is
    /// gone. Nothing for those that have no such whitespace.
    known: HashMap<(usize, u64, u32), (WeakDocument, Option<Node>)>,
    prune_at: usize,
}

impl Prepared {
    fn get(&self, package: usize, document: &Node) -> Option<Node> {
        let (tree, node, _) = document.identity();
        let (_, prepared) = self.known.get(&(package, tree, node))?;
        Some(prepared.clone().unwrap_or_else(|| document.clone()))
    }

    /// Keeps what a document becomes, unless another thread was faster. Returns the one that counts.
    fn remember(&mut self, package: usize, document: &Node, prepared: Node) -> Node {
        if let Some(known) = self.get(package, document) {
            return known;
        }
        let mut insert = |of: &Node, prepared| {
            let (tree, node, _) = of.identity();
            self.known.insert((package, tree, node), (of.document().downgrade(), prepared));
        };
        insert(&prepared, None);
        if *document != prepared {
            insert(document, Some(prepared.clone()));
        }
        if self.known.len() >= self.prune_at.max(MIN_PRUNED) {
            self.known.retain(|_, (original, _)| original.is_alive());
            self.prune_at = 2 * self.known.len();
        }
        prepared
    }
}

/// What is needed to start a transformation.
pub(crate) struct Setup {
    pub program: Arc<Program>,
    pub main: usize,
    pub xpath: ProgramContext,
    pub parameters: HashMap<QName, Sequence>,
    pub output_base: Option<String>,
    pub evaluate_enabled: bool,
    pub assertions: bool,
    /// Whether functions that leave the transformation keep their messages to themselves.
    pub silent: bool,
    /// Whether errors in global variables count where patterns use them.
    pub strict_variables: bool,
    pub build_trees: Option<bool>,
    /// The version of HTML if the stylesheet does not say it.
    pub html_version: Option<String>,
    /// How much of a streamed document is kept for a second pass.
    pub remembered: usize,
    pub destination: Option<Destination>,
    pub output_change: Option<OutputChange>,
    pub transformer: Arc<crate::function::TransformFunction>,
    pub profile: bool,
    pub documents: PreparedDocuments,
}

impl Runtime {
    pub fn new(setup: Setup) -> Rc<Self> {
        let globals = vec![GlobalState::New; setup.program.globals.len()];
        setup.xpath.documents.set_waiting_size(fork::waiting_size(setup.remembered));
        Rc::new(Self {
            program: setup.program,
            main: setup.main,
            xpath: setup.xpath,
            parameters: setup.parameters,
            global_item: RefCell::default(),
            output_base: setup.output_base,
            evaluate_enabled: setup.evaluate_enabled,
            assertions: setup.assertions,
            silent: setup.silent,
            build_trees: setup.build_trees,
            html_version: setup.html_version,
            output_change: setup.output_change,
            transformer: setup.transformer,
            current: RefCell::default(),
            package: Cell::new(setup.main),
            globals: RefCell::new(globals),
            blank: Rc::new(Dynamic { temporary: true, ..Dynamic::default() }),
            counted: RefCell::default(),
            trees: RefCell::default(),
            spare_slots: RefCell::default(),
            keys: RefCell::default(),
            accumulators: RefCell::default(),
            calls: RefCell::default(),
            messages: RefCell::default(),
            warnings: RefCell::default(),
            doubtful: RefCell::default(),
            strict_variables: setup.strict_variables,
            results: RefCell::default(),
            result_uris: RefCell::default(),
            opened: RefCell::default(),
            read: RefCell::default(),
            read_files: RefCell::default(),
            prepared_documents: setup.documents,
            siblings: RefCell::default(),
            evaluation_libraries: RefCell::default(),
            named_rules: RefCell::default(),
            streams: RefCell::default(),
            streamed: Cell::default(),
            destination: setup.destination,
            remembered: setup.remembered,
            branch: RefCell::default(),
            attempts: Cell::default(),
            home: HomeCell::new(),
            profile: setup.profile.then(Recorder::default),
        })
    }

    pub fn budget(&self) -> &WorkBudget {
        &self.xpath.budget
    }

    pub fn check_stack(&self) -> Result<()> {
        if self.xpath.guard.exhausted() {
            return Err(Error::dynamic_limit_of(
                nimloth_xdm::LimitKind::Depth,
                "templates or functions call each other too deeply",
            ));
        }
        Ok(())
    }

    /// Does something that profiles list.
    #[inline(never)]
    fn measured<T>(&self, key: Key, work: impl FnOnce() -> T) -> T {
        let Some(recorder) = &self.profile else { return work() };
        recorder.enter(key, self.budget().spent());
        let result = work();
        recorder.leave(self.budget().spent());
        result
    }

    /// Evaluates an expression.
    pub fn eval(self: &Rc<Self>, xp: &Xp, cx: &Cx, frame: &Frame) -> Result<Sequence> {
        self.eval_for(xp, cx, frame, cx.item())
    }

    /// Evaluates an expression where `fn:current` is `initial`.
    pub fn eval_for(self: &Rc<Self>, xp: &Xp, cx: &Cx, frame: &Frame, initial: Option<&Item>) -> Result<Sequence> {
        if let (Some(_), Xp::Expression(expression, ..)) = (&self.profile, xp) {
            let key = (ProfileKind::Expression, Arc::as_ptr(expression) as usize);
            return self.measured(key, || self.eval_now(xp, cx, frame, initial));
        }
        self.eval_now(xp, cx, frame, initial)
    }

    /// The same for a condition: a value with the same effective boolean value, which is a number only if that of
    /// the expression is one. Of nodes, the first one is enough.
    pub fn condition(self: &Rc<Self>, xp: &Xp, cx: &Cx, frame: &Frame, initial: Option<&Item>) -> Result<Sequence> {
        match xp {
            Xp::Expression(expression, ..) if expression.asks_for_nodes() && !self.xpath.documents.is_streaming() => {
                if self.profile.is_some() {
                    let key = (ProfileKind::Expression, Arc::as_ptr(expression) as usize);
                    return self.measured(key, || self.eval_hosted(xp, cx, frame, initial, true));
                }
                self.eval_hosted(xp, cx, frame, initial, true)
            }
            _ => self.eval_for(xp, cx, frame, initial),
        }
    }

    fn eval_now(self: &Rc<Self>, xp: &Xp, cx: &Cx, frame: &Frame, initial: Option<&Item>) -> Result<Sequence> {
        if self.xpath.documents.is_streaming() {
            return self.eval_streaming(xp, cx, frame, initial);
        }
        if let Xp::Expression(expression, variables, _) = xp {
            let variable = |index| self.variable(variables, index, frame);
            if let Some(value) = expression.evaluate_short(&self.xpath, cx.focus.as_ref(), &variable)? {
                return Ok(value);
            }
        }
        self.eval_hosted(xp, cx, frame, initial, false)
    }

    /// The same while a document is read, whose errors count more.
    #[inline(never)]
    fn eval_streaming(self: &Rc<Self>, xp: &Xp, cx: &Cx, frame: &Frame, initial: Option<&Item>) -> Result<Sequence> {
        let result = self.eval_hosted(xp, cx, frame, initial, false);
        self.settle()?;
        result
    }

    /// The frame of this function is a part of every nested call.
    #[inline(never)]
    fn eval_hosted(
        self: &Rc<Self>,
        xp: &Xp,
        cx: &Cx,
        frame: &Frame,
        initial: Option<&Item>,
        is_condition: bool,
    ) -> Result<Sequence> {
        let (expression, variables, package) = match xp {
            Xp::Failure(error) => return Err(error.clone()),
            Xp::Expression(expression, variables, package) => (expression, variables, *package),
        };
        if let Some(value) = expression.constant() {
            return Ok(value.clone());
        }
        let host: Rc<dyn Host> = Rc::clone(self) as Rc<dyn Host>;
        let previous = self.current.replace(Rc::clone(&cx.dynamic));
        let package = self.package.replace(package);
        let result = frame.lend(|join| {
            let variable = |index| self.variable(variables, index, frame);
            let focus = cx.focus.as_ref();
            if is_condition {
                return expression.evaluate_condition(&self.xpath, &host, focus, initial, &variable, join);
            }
            expression.evaluate_joined(&self.xpath, &host, focus, initial, &variable, join)
        });
        self.current.replace(previous);
        self.package.set(package);
        result
    }

    /// The value of a variable of an expression.
    #[inline(never)]
    fn variable(self: &Rc<Self>, variables: &[VarRef], index: usize, frame: &[Sequence]) -> Result<Sequence> {
        match variables.get(index) {
            Some(VarRef::Local(slot)) => Ok(frame.get(*slot).cloned().unwrap_or_default()),
            Some(VarRef::Global(symbol)) => self.global(*symbol),
            None => Ok(Sequence::empty()),
        }
    }

    /// The effective boolean value of an expression.
    pub fn test(self: &Rc<Self>, xp: &Xp, cx: &Cx, frame: &Frame) -> Result<bool> {
        self.condition(xp, cx, frame, cx.item())?.effective_boolean_value()
    }

    pub fn atomize(&self, value: &Sequence) -> Result<Atoms> {
        value.atoms_within(self.budget(), self.xpath.limits.max_sequence_length)
    }

    /// The effective value of an attribute value template.
    #[inline(never)]
    pub fn avt<'t>(self: &Rc<Self>, avt: &'t Avt, cx: &Cx, frame: &Frame) -> Result<Cow<'t, str>> {
        let parts = match avt {
            Avt::Fixed(text) => return Ok(Cow::Borrowed(text)),
            Avt::Parts(parts) => parts,
        };
        let mut out = String::new();
        for part in parts {
            match part {
                AvtPart::Text(text) => out.push_str(text),
                AvtPart::Expression(xp, first) => {
                    let mut value = self.eval(xp, cx, frame)?;
                    if *first && value.len() > 1 {
                        value = value.first().cloned().map(Sequence::one).unwrap_or_default();
                    }
                    out.push_str(&self.simple_of(&value, " ")?);
                }
            }
        }
        Ok(Cow::Owned(out))
    }

    pub fn optional_avt<'t>(
        self: &Rc<Self>,
        avt: &'t Option<Avt>,
        cx: &Cx,
        frame: &Frame,
    ) -> Result<Option<Cow<'t, str>>> {
        avt.as_ref().map(|a| self.avt(a, cx, frame)).transpose()
    }

    /// Applies the function conversion rules; `code` is that of the error.
    #[inline(never)]
    pub fn convert(&self, value: Sequence, ty: &SequenceType, code: &str) -> Result<Sequence> {
        convert_argument(value, ty, &self.xpath.limits, self.budget())
            .map_err(|e| if e.is("XPTY0004") || e.is("FORG0001") { Error::new(code, e.message()) } else { e })
    }

    /// The same for the value of a parameter, which the error names.
    pub fn convert_param(&self, value: Sequence, ty: &SequenceType, name: &QName) -> Result<Sequence> {
        self.convert(value, ty, "XTTE0590").map_err(|e| of_param(e, name))
    }

    /// The default value of a parameter. Its errors are those of the declaration, and not of the call.
    #[inline(never)]
    pub fn default_value(self: &Rc<Self>, param: &Param, cx: &Cx, frame: &mut Frame) -> Result<Sequence> {
        self.value(&param.value, cx, frame).map_err(|e| of_param(e, &param.name).with_origin(&param.place))
    }

    /// The items that a sequence constructor yields.
    #[inline(never)]
    pub fn body(self: &Rc<Self>, body: &Body, cx: &Cx, frame: &mut Frame) -> Result<Sequence> {
        if let [Instr::Sequence(xp)] = body.as_slice() {
            return self.eval(xp, cx, frame);
        }
        let mut out = Out::items();
        self.exec(body, cx, frame, &mut out)?;
        out.finish()
    }

    pub fn content(self: &Rc<Self>, content: &Content, cx: &Cx, frame: &mut Frame) -> Result<Sequence> {
        match content {
            Content::Select(xp) => self.eval(xp, cx, frame),
            Content::Body(body) => self.body(body, cx, frame),
        }
    }

    /// The value of a variable or parameter (§9.3).
    #[inline(never)]
    pub fn value(self: &Rc<Self>, value: &Value, cx: &Cx, frame: &mut Frame) -> Result<Sequence> {
        let result = match &value.content {
            Content::Select(xp) => self.eval(xp, cx, frame)?,
            Content::Body(body) => {
                let cx = cx.temporary();
                if value.tree {
                    let mut out = Out::document(value.base.as_deref());
                    self.exec(body, &cx, frame, &mut out)?;
                    out.finish()?
                } else {
                    self.body(body, &cx, frame)?
                }
            }
        };
        match &value.ty {
            Some(ty) => self.convert(result, ty, value.code),
            None => Ok(result),
        }
    }

    /// The value of a global variable, by its symbol.
    #[inline(never)]
    pub fn global(self: &Rc<Self>, symbol: usize) -> Result<Sequence> {
        let index = self.program.global_symbols.get(symbol).copied().unwrap_or(usize::MAX);
        let state = self.globals.borrow().get(index).cloned();
        match state {
            Some(GlobalState::Done(value)) => return Ok(value),
            Some(GlobalState::Failed(error)) => return Err(error),
            Some(GlobalState::New) => {}
            Some(GlobalState::Busy) | None => {
                let name = self.program.globals.get(index).map(|g| g.name.lexical()).unwrap_or_default();
                return Err(Error::new("XTDE0640", format!("the value of ${name} depends on itself")));
            }
        }
        if let Some(value) = self.home.get().and_then(|home| home.global(index)) {
            self.set_global(index, GlobalState::Done(value.clone()));
            return Ok(value);
        }
        self.set_global(index, GlobalState::Busy);
        let key = (ProfileKind::Variable, index);
        let value =
            self.measured(key, || self.compute_global(index)).map_err(|e| match self.program.places.origin(key) {
                Some(origin) => e.with_origin(&origin),
                None => e,
            });
        let value = value.map_err(Error::in_global).map(|value| match self.home.get() {
            Some(home) => home.remember(index, value),
            None => value,
        });
        let state = match &value {
            Ok(value) => GlobalState::Done(value.clone()),
            Err(error) if is_lasting(error) => GlobalState::Failed(error.clone()),
            Err(_) => GlobalState::New,
        };
        self.set_global(index, state);
        value
    }

    /// The global variables that have a value already.
    pub fn known_globals(&self) -> Vec<(usize, Sequence)> {
        let globals = self.globals.borrow();
        let known = globals.iter().enumerate().filter_map(|(index, state)| match state {
            GlobalState::Done(value) => Some((index, value.clone())),
            _ => None,
        });
        known.collect()
    }

    fn set_global(&self, index: usize, state: GlobalState) {
        if let Some(place) = self.globals.borrow_mut().get_mut(index) {
            *place = state;
        }
    }

    #[inline(never)]
    fn compute_global(self: &Rc<Self>, index: usize) -> Result<Sequence> {
        self.check_stack()?;
        let program = Arc::clone(&self.program);
        let Some(global) = program.globals.get(index) else { return Ok(Sequence::empty()) };
        if let Some(value) = &global.fixed {
            return Ok(value.clone());
        }
        if global.is_open {
            if let Some(value) = self.parameters.get(&global.name) {
                return match &global.value.ty {
                    Some(ty) => self.convert_param(value.clone(), ty, &global.name),
                    None => Ok(value.clone()),
                };
            }
        }
        if global.required {
            let message = format!("there is no value for the parameter ${}", global.name.lexical());
            return Err(Error::new("XTDE0050", message));
        }
        // Only the top-level package sees the global context item.
        let item = if global.package == self.main { self.global_item.borrow().clone() } else { None };
        let cx = Cx::of_function(item.map(Focus::on));
        let mut frame = vec![Sequence::empty(); global.slots];
        self.value(&global.value, &cx, &mut Frame::of(&mut frame))
    }

    /// Parameters without which the transformation cannot start.
    pub fn check_parameters(self: &Rc<Self>) -> Result<()> {
        let Some(package) = self.program.packages.get(self.main) else { return Ok(()) };
        let mut symbols: Vec<usize> = package.variables.values().map(|(symbol, _)| *symbol).collect();
        symbols.sort_unstable();
        for symbol in &symbols {
            let index = self.program.global_symbols.get(*symbol).copied().unwrap_or(usize::MAX);
            // Those of used packages count when they are needed.
            let Some(global) = self.program.globals.get(index).filter(|g| g.is_open) else { continue };
            let is_own = global.package == self.main;
            if is_own && global.required && global.fixed.is_none() && !self.parameters.contains_key(&global.name) {
                let message = format!("there is no value for the parameter ${}", global.name.lexical());
                return Err(Error::new("XTDE0050", message));
            }
            if self.parameters.contains_key(&global.name) {
                self.global(*symbol)?;
            }
        }
        Ok(())
    }

    /// Says which parameters of the host the stylesheet does not have (they are no error, §9.5).
    pub fn warn_of_unknown_parameters(&self) {
        let is_known = |name: &QName| self.program.globals.iter().any(|g| g.is_open && g.name == *name);
        let mut unknown: Vec<String> =
            self.parameters.keys().filter(|name| !is_known(name)).map(|name| name.readable()).collect();
        unknown.sort_unstable();
        for name in unknown {
            self.warn(format!("the stylesheet has no parameter {name}"));
        }
    }

    /// Calls a stylesheet function (§10.3).
    #[inline(never)]
    pub fn call_function(self: &Rc<Self>, symbol: usize, args: &[Sequence]) -> Result<Sequence> {
        self.check_stack()?;
        self.budget().spend(1)?;
        let index = self.program.function_symbols.get(symbol).copied();
        self.call_implementation(index.unwrap_or(usize::MAX), args)
    }

    /// Calls a function that was looked up in a package.
    pub fn call_found(self: &Rc<Self>, symbol: usize, package: usize, args: &[Sequence]) -> Result<Sequence> {
        self.check_stack()?;
        self.budget().spend(1)?;
        let index = self.program.packages.get(package).and_then(|p| p.implementations.get(&symbol).copied());
        self.call_implementation(index.unwrap_or(usize::MAX), args)
    }

    /// The variables of a function when it is called.
    #[inline(never)]
    fn arguments(&self, function: &Function, args: &[Sequence]) -> Result<Vec<Sequence>> {
        let mut frame = vec![Sequence::empty(); function.slots.max(args.len())];
        for ((place, arg), ty) in frame.iter_mut().zip(args).zip(&function.params) {
            *place = self.convert(arg.clone(), ty, "XPTY0004")?;
        }
        Ok(frame)
    }

    /// The result of a call that was made before.
    #[inline(never)]
    fn known_call(&self, index: usize, key: &[keys::Atom]) -> Option<Sequence> {
        let call = (index, key.to_vec());
        let known = self.calls.borrow().get(&call).cloned();
        known.or_else(|| self.home.get()?.known_call(&call))
    }

    /// The results of functions that are kept.
    pub fn known_calls(&self) -> Vec<(Call, Sequence)> {
        self.calls.borrow().iter().map(|(call, value)| (call.clone(), value.clone())).collect()
    }

    #[inline(never)]
    fn call_implementation(self: &Rc<Self>, index: usize, args: &[Sequence]) -> Result<Sequence> {
        let program = Arc::clone(&self.program);
        let Some(function) = program.functions.get(index) else {
            return Err(Error::new("XPST0017", "the function has no implementation"));
        };
        let key = if function.cache { keys::call_key(args) } else { None };
        if let Some(value) = key.as_ref().and_then(|key| self.known_call(index, key)) {
            return Ok(value);
        }
        let mut frame = self.arguments(function, args)?;
        let cx = Cx::of_function(None);
        let mut value = match &self.profile {
            None => self.body(&function.body, &cx, &mut Frame::of(&mut frame))?,
            Some(_) => self.measured((ProfileKind::Function, index), || {
                self.body(&function.body, &cx, &mut Frame::of(&mut frame))
            })?,
        };
        if let Some(ty) = &function.ty {
            value = self.convert(value, ty, "XTTE0780").map_err(|e| self.of_result(e, index))?;
        }
        if let Some(key) = key {
            if let Some(home) = self.home.get() {
                value = home.remember_call((index, key.clone()), value);
            }
            self.calls.borrow_mut().insert((index, key), value.clone());
        }
        Ok(value)
    }

    /// Names the function whose result has another type, and says where it is.
    #[cold]
    fn of_result(&self, error: Error, index: usize) -> Error {
        let key = (ProfileKind::Function, index);
        let (Some(name), Some(origin)) = (self.program.places.text(key), self.program.places.origin(key)) else {
            return error;
        };
        let error = match error.is("XTTE0780") {
            true => Error::new("XTTE0780", format!("the result of {name}: {}", error.message())),
            false => error,
        };
        error.with_origin(&origin)
    }

    /// Executes a template (§10.1) and writes its result.
    #[inline(never)]
    pub fn call_template(
        self: &Rc<Self>,
        index: usize,
        passed: Passed,
        cx: &Cx,
        mut join: Joining<'_>,
        out: &mut Out,
    ) -> Result<()> {
        let mut call = self.next_template(index, passed, cx, join.lend(), out)?;
        let mut count = 0;
        while let Flow::Call(next) = call {
            count += 1;
            if count > MAX_TAIL_CALLS {
                return Err(Error::dynamic_limit_of(
                    nimloth_xdm::LimitKind::Depth,
                    "templates call each other without end",
                ));
            }
            call = self.next_template(next.template, next.passed, &next.cx, join.lend(), out).map_err(|e| {
                // The instruction is long over.
                match &next.place {
                    Some(place) => e.with_origin(place),
                    None => e,
                }
            })?;
        }
        Ok(())
    }

    fn next_template(
        self: &Rc<Self>,
        index: usize,
        passed: Passed,
        cx: &Cx,
        join: Joining<'_>,
        out: &mut Out,
    ) -> Result<Flow> {
        match &self.profile {
            None => self.execute_template(index, passed, cx, join, out),
            Some(_) => {
                self.measured((ProfileKind::Template, index), || self.execute_template(index, passed, cx, join, out))
            }
        }
    }

    /// Places for variables, in memory that was used before if there is any.
    fn slots(&self, count: usize) -> Vec<Sequence> {
        if count == 0 {
            return Vec::new();
        }
        let mut slots = self.spare_slots.borrow_mut().pop().unwrap_or_default();
        slots.resize(count, Sequence::empty());
        slots
    }

    fn give_back(&self, mut slots: Vec<Sequence>) {
        if slots.capacity() > 0 {
            slots.clear();
            let mut spare = self.spare_slots.borrow_mut();
            if spare.len() < 64 {
                spare.push(slots);
            }
        }
    }

    /// Executes a template up to a call at its end.
    #[inline(never)]
    fn execute_template(
        self: &Rc<Self>,
        index: usize,
        passed: Passed,
        cx: &Cx,
        mut join: Joining<'_>,
        out: &mut Out,
    ) -> Result<Flow> {
        self.check_stack()?;
        self.budget().spend(1)?;
        let program = Arc::clone(&self.program);
        let Some(template) = program.templates.get(index) else {
            return Err(Error::new("XTDE0040", "the template has no implementation"));
        };
        if template.is_abstract {
            return Err(Error::new("XTDE3052", "the template is abstract"));
        }
        let mut changed;
        let mut cx = cx;
        if !Rc::ptr_eq(&cx.dynamic.tunnel, &passed.tunnel) || cx.dynamic.merge_key.is_some() {
            changed = cx.with(|d| {
                d.tunnel = Rc::clone(&passed.tunnel);
                d.merge_group = None;
                d.merge_key = None;
            });
            cx = &changed;
        }
        self.context_item(template, cx)?;
        if template.context.usage == Usage::Absent {
            changed = Cx { focus: None, dynamic: Rc::clone(&cx.dynamic) };
            cx = &changed;
        }
        let mut slots = self.slots(template.slots);
        let mut frame = Frame::new(&mut slots, join.lend());
        self.bind(template, &passed, cx, &mut frame)?;
        drop(passed);
        let Some(ty) = &template.ty else {
            let flow = self.exec_until_call(&template.body, cx, &mut frame, out, true);
            self.give_back(slots);
            return flow;
        };
        let value = self.body(&template.body, cx, &mut frame)?;
        let value = self.convert(value, ty, "XTTE0505")?;
        out.sequence(&value, self.budget())?;
        Ok(Flow::Normal)
    }

    /// `xsl:context-item` (§10.1.1)
    #[inline(never)]
    fn context_item(&self, template: &Template, cx: &Cx) -> Result<()> {
        let context = &template.context;
        if context.usage == Usage::Absent {
            return Ok(());
        }
        let Some(item) = cx.item() else {
            if context.usage == Usage::Required {
                return Err(Error::new("XTTE3090", "the template needs a context item"));
            }
            return Ok(());
        };
        if let Some(ty) = &context.ty {
            if !ty.matches_within(&Sequence::one(item.clone()), self.budget())? {
                return Err(Error::new("XTTE0590", format!("the context item is not of the type {ty}")));
            }
        }
        Ok(())
    }

    /// Gives the parameters of a template their values.
    #[inline(never)]
    fn bind(self: &Rc<Self>, template: &Template, passed: &Passed, cx: &Cx, frame: &mut Frame) -> Result<()> {
        for param in &template.params {
            let given = if param.tunnel {
                passed.tunnel.get(&param.name)
            } else {
                passed.plain.iter().find(|(n, _)| *n == param.name).map(|(_, v)| v)
            };
            let value = match (given, &param.ty) {
                (Some(value), Some(ty)) => self.convert_param(value.clone(), ty, &param.name)?,
                (Some(value), None) => value.clone(),
                (None, _) if param.required => {
                    let message = format!("there is no value for the parameter ${}", param.name.lexical());
                    return Err(Error::new("XTDE0700", message));
                }
                (None, _) => self.default_value(param, cx, frame)?,
            };
            if let Some(place) = frame.get_mut(param.slot) {
                *place = value;
            }
        }
        Ok(())
    }

    /// Evaluates `xsl:with-param` elements.
    #[inline(never)]
    pub fn passed(self: &Rc<Self>, params: &[WithParam], cx: &Cx, frame: &mut Frame) -> Result<Passed> {
        let mut plain = Vec::new();
        let mut tunnel = Rc::clone(&cx.dynamic.tunnel);
        for param in params {
            let value = self.value(&param.value, cx, frame).map_err(|e| of_param(e, &param.name))?;
            if param.tunnel {
                Rc::make_mut(&mut tunnel).insert(param.name.clone(), value);
            } else {
                plain.push((param.name.clone(), value));
            }
        }
        Ok(Passed { plain, tunnel })
    }

    pub fn warn(&self, message: String) {
        self.bind_branch();
        let mut warnings = self.warnings.borrow_mut();
        if warnings.len() < 1000 {
            warnings.push(message);
        }
    }

    /// Removes whitespace from a source document (§4.4.2).
    pub fn strip(&self, document: Node, package: usize) -> Result<Node> {
        let number = package;
        let Some(package) = self.program.packages.get(package) else { return Ok(document) };
        if package.spaces.is_empty() && !(package.strip_types && document.document().is_typed()) {
            return Ok(document);
        }
        if let Some(done) = self.prepared_documents.lock().ok().and_then(|known| known.get(number, &document)) {
            return Ok(done);
        }
        let stripped = crate::space::strip(&document, &package.spaces, package.strip_types, self.budget())?;
        if let Ok(mut documents) = self.prepared_documents.lock() {
            return Ok(documents.remember(number, &document, stripped));
        }
        Ok(stripped)
    }
}

/// The transformation that a function belongs to.
pub(crate) fn runtime(context: &dyn FunctionContext) -> Result<Rc<Runtime>> {
    context
        .host()
        .and_then(|host| host.downcast::<Runtime>().ok())
        .ok_or_else(|| Error::new("XPST0017", "the function is only available in a transformation"))
}

/// Whether a handler of errors must pass on this one.
pub(crate) fn is_fatal(error: &Error) -> bool {
    // A circularity is not an error of a single expression.
    is_limit(error) || error.category() == ErrorCategory::Limit || error.is("XTDE0640")
}
