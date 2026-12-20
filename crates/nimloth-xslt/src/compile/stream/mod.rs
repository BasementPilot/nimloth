//! Streamability (§19): whether a construct that is declared to be streamable
//! is guaranteed to be. The analysis works on the elements of the stylesheet
//! and the syntax trees of its expressions, after everything is compiled.
//! Every construct gets a static type, a posture and a sweep.

mod checks;
mod expression;
mod functions;
mod instructions;
mod patterns;
mod types;

use std::collections::HashMap;
use std::rc::Rc;

use nimloth_xdm::types::ItemType;
use nimloth_xdm::{Error, ErrorCategory, QName, Result};

use super::{Compiler, Original};
use crate::tree::Elem;
use types::{Kinds, Type, Usage};

/// Where the nodes of a value are, relative to the streamed document (§19.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Posture {
    /// Not in it.
    Grounded,
    /// Ancestors of the current node, or their attributes.
    Climbing,
    /// Nodes of which none is in another.
    Striding,
    /// Descendants, which can be in each other.
    Crawling,
    /// Anywhere.
    Roaming,
}

/// How far the position in the streamed document moves (§19.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Sweep {
    Motionless,
    Consuming,
    FreeRanging,
}

/// What the analysis finds out about a construct.
#[derive(Clone, Debug)]
struct Props {
    posture: Posture,
    sweep: Sweep,
    ty: Type,
    /// Whether nodes are known not to be in each other though the posture is
    /// crawling.
    separate: bool,
}

impl Props {
    /// Constructs that are roaming or free-ranging are always both.
    fn new(posture: Posture, sweep: Sweep, ty: impl Into<Type>) -> Self {
        let ty = ty.into();
        if posture == Posture::Roaming || sweep == Sweep::FreeRanging {
            return Self { posture: Posture::Roaming, sweep: Sweep::FreeRanging, ty, separate: false };
        }
        Self { posture, sweep, ty, separate: false }
    }

    fn grounded(ty: impl Into<Type>) -> Self {
        Self::new(Posture::Grounded, Sweep::Motionless, ty)
    }

    fn roaming(ty: impl Into<Type>) -> Self {
        Self::new(Posture::Roaming, Sweep::FreeRanging, ty)
    }

    fn is_roaming(&self) -> bool {
        self.posture == Posture::Roaming
    }

    fn is_still(&self) -> bool {
        self.sweep == Sweep::Motionless
    }

    fn is_fixed(&self) -> bool {
        self.posture == Posture::Grounded && self.is_still()
    }

    /// The type-adjusted posture and sweep (§19), for a result whose nodes
    /// are only read if the type is atomic.
    fn adjusted(&self, usage: Usage) -> Self {
        let mut general = General::default();
        general.push(self, if usage == Usage::Navigation { Usage::Transmission } else { usage });
        general.finish(self.ty.clone())
    }
}

/// The general streamability rules (§19.8.1).
#[derive(Default)]
struct General {
    /// Whether an operand is free-ranging.
    free: bool,
    /// How many operands are potentially consuming.
    consuming: usize,
    /// Whether these are all alternatives.
    choice: bool,
    /// Whether these are all motionless and have the posture of the first.
    alike: bool,
    /// The first of these, and whether it can be evaluated several times.
    first: Option<(Posture, Sweep, Usage, bool)>,
    /// The postures of the alternatives, as bits, and their widest sweep.
    postures: u8,
    widest: Option<Sweep>,
}

impl General {
    fn push(&mut self, operand: &Props, usage: Usage) {
        self.operand(operand, usage, false, false);
    }

    /// An operand that can be evaluated more than once.
    fn push_higher(&mut self, operand: &Props, usage: Usage) {
        self.operand(operand, usage, true, false);
    }

    /// One of several operands of which only one is evaluated.
    fn push_choice(&mut self, operand: &Props, usage: Usage) {
        self.operand(operand, usage, false, true);
    }

    fn operand(&mut self, operand: &Props, usage: Usage, higher: bool, choice: bool) {
        let Props { posture, sweep, ty, .. } = operand;
        let childless = !ty.kinds.meets(Kinds::PARENTS);
        let adjusted = match (posture, usage) {
            (Posture::Roaming, _) => Sweep::FreeRanging,
            (Posture::Grounded, _) | (_, Usage::Inspection | Usage::Transmission) => *sweep,
            (_, Usage::Absorption) if childless => *sweep,
            (Posture::Climbing, _) | (_, Usage::Navigation) => Sweep::FreeRanging,
            (_, Usage::Absorption) => (*sweep).max(Sweep::Consuming),
        };
        self.free |= adjusted == Sweep::FreeRanging;
        if choice {
            self.postures |= 1 << *posture as u8;
            self.widest = self.widest.max(Some(adjusted));
        }
        let transmitted = usage == Usage::Transmission && *posture != Posture::Grounded;
        if adjusted != Sweep::Consuming && !transmitted {
            return;
        }
        self.consuming += 1;
        let still = adjusted == Sweep::Motionless;
        match &self.first {
            None => {
                self.first = Some((*posture, adjusted, usage, higher));
                self.choice = choice;
                self.alike = still;
            }
            Some((other, ..)) => {
                self.choice &= choice;
                self.alike &= still && other == posture;
            }
        }
    }

    /// The combined posture of the alternatives (§19).
    fn combined(&self) -> Posture {
        let bit = |p: Posture| 1 << p as u8;
        let streamed = self.postures & !bit(Posture::Grounded);
        if streamed == 0 {
            Posture::Grounded
        } else if streamed == bit(Posture::Climbing) {
            Posture::Climbing
        } else if streamed == bit(Posture::Striding) {
            Posture::Striding
        } else if streamed & !bit(Posture::Striding) == bit(Posture::Crawling) {
            Posture::Crawling
        } else {
            Posture::Roaming
        }
    }

    /// Why the result is roaming.
    fn reason(&self) -> Option<&'static str> {
        if self.free {
            return Some("navigates from a streamed node or keeps it");
        }
        match &self.first {
            Some((.., higher)) if self.consuming == 1 => higher.then_some("reads the streamed document repeatedly"),
            Some(_) if !self.choice && !self.alike => Some("reads the streamed document more than once"),
            Some(_) if self.choice && self.combined() == Posture::Roaming => {
                Some("has alternatives that return streamed nodes of different kinds")
            }
            _ => None,
        }
    }

    fn finish(&self, ty: impl Into<Type>) -> Props {
        if self.reason().is_some() {
            return Props::roaming(ty);
        }
        match self.first {
            None => Props::grounded(ty),
            Some(_) if self.consuming > 1 && self.choice => {
                Props::new(self.combined(), self.widest.unwrap_or(Sweep::Motionless), ty)
            }
            Some((posture, sweep, Usage::Transmission, _)) => Props::new(posture, sweep, ty),
            Some(_) => Props::new(Posture::Grounded, Sweep::Consuming, ty),
        }
    }
}

/// The focus of the outermost expression, for `fn:current`.
#[derive(Clone)]
struct Current {
    posture: Posture,
    ty: Type,
    /// Whether an operand that can be evaluated repeatedly lies between.
    repeated: bool,
    /// Whether the expression is in a pattern.
    pattern: bool,
}

/// The innermost `xsl:for-each-group` or `xsl:merge` around a construct.
#[derive(Clone)]
struct Group {
    posture: Posture,
    sweep: Sweep,
    /// Whether nothing lies between that is evaluated repeatedly or has
    /// another focus.
    direct: bool,
    /// Whether an `xsl:source-document` lies between.
    beyond: bool,
}

/// What a construct depends on.
#[derive(Clone)]
struct Env {
    /// The posture of the context item, and its type.
    posture: Posture,
    ty: Type,
    current: Option<Current>,
    group: Option<Group>,
    /// Whether an `xsl:merge` is around, and an `xsl:source-document` between.
    merge: Option<bool>,
    /// In an accumulator rule, whether it is one for the end of nodes.
    rule: Option<bool>,
    /// Whether the construct is in a sequence constructor.
    constructor: bool,
    /// Whether the focus is that of the innermost instruction.
    own_focus: bool,
    /// Whether an instruction that reads the streamed document precedes in
    /// a sequence constructor around.
    read: bool,
    /// How many constructs around evaluate this one repeatedly.
    depth: u32,
}

impl Env {
    fn new(posture: Posture, ty: impl Into<Type>) -> Self {
        Self {
            posture,
            ty: ty.into(),
            current: None,
            group: None,
            merge: None,
            rule: None,
            constructor: false,
            own_focus: true,
            read: false,
            depth: 0,
        }
    }

    /// The same focus in something that is evaluated repeatedly.
    fn repeated(&self) -> Self {
        let mut env = self.clone();
        env.depth += 1;
        if let Some(current) = &mut env.current {
            current.repeated = true;
        }
        if let Some(group) = &mut env.group {
            group.direct = false;
        }
        env
    }

    /// The focus that the items of a construct set.
    fn focus(&self, posture: Posture, ty: Type) -> Self {
        let mut env = self.repeated();
        env.posture = posture;
        env.ty = ty;
        env.own_focus = false;
        env
    }

    /// The focus of what is evaluated for each of these items.
    fn focus_on(&self, items: &Props) -> Self {
        self.focus(items.posture, items.ty.clone())
    }

    /// Without a focus (§19.5).
    fn unfocused(&self) -> Self {
        self.focus(Posture::Roaming, Kinds::NONE.into())
    }

    /// What distinguishes environments of the same expression.
    fn key(&self) -> Key {
        let current = self.current.as_ref().map(|c| (c.posture, c.ty.kinds, c.repeated));
        (self.posture, self.ty.kinds, current, self.depth)
    }
}

type Key = (Posture, Kinds, Option<(Posture, Kinds, bool)>, u32);

/// A variable in scope.
struct Variable {
    name: QName,
    ty: Type,
    streamed: Option<Streamed>,
}

/// A variable for streamed nodes: the streaming parameter of a function
/// (§19.8.5) or the variable of a quantified expression.
struct Streamed {
    /// The posture and sweep of references to it.
    posture: Posture,
    sweep: Sweep,
    /// `Env::depth` where it is declared.
    depth: u32,
}

/// Analyses the constructs of a package.
pub(super) struct Analysis<'x, 'a, 's> {
    compiler: &'x mut Compiler<'a, 's>,
    /// Variables and parameters that are not global.
    locals: Vec<Variable>,
    /// What is known about global variables without declared type.
    globals: HashMap<usize, Rc<ItemType>>,
    /// How the parameters of the iterations around are used.
    iterations: Vec<HashMap<QName, Usage>>,
    /// The predicates and paths of the expression that were analysed already,
    /// by address, and why they are not streamable.
    known: HashMap<(usize, Key), (Props, Option<String>)>,
    /// The text of the expression.
    source: String,
    /// Why the first construct is not streamable.
    reason: Option<String>,
    /// Whether an `xsl:source-document` contains `fn:current-group` or
    /// `fn:current-merge-group` for an instruction around it.
    escaped: bool,
}

impl<'x, 'a, 's> Analysis<'x, 'a, 's> {
    pub fn new(compiler: &'x mut Compiler<'a, 's>) -> Self {
        Self {
            compiler,
            locals: Vec::new(),
            globals: HashMap::new(),
            iterations: Vec::new(),
            known: HashMap::new(),
            source: String::new(),
            reason: None,
            escaped: false,
        }
    }

    /// Sets what `xsl:original` stands for in what is analysed next.
    pub fn in_override(&mut self, original: Option<Original>) -> Result<()> {
        self.compiler.original = original;
        self.compiler.build_library()
    }

    fn enter(&self) -> Result<()> {
        if self.compiler.shared.guard.exhausted() {
            return Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, "the stylesheet is nested too deeply"));
        }
        self.compiler.shared.budget.spend(1)
    }

    /// Notes why something is not streamable; the first reason counts, which
    /// is that of the innermost construct.
    fn blame(&mut self, reason: impl FnOnce() -> String) {
        if self.reason.is_none() {
            self.reason = Some(reason());
        }
    }

    /// The result of the general rules for an element.
    fn result(&mut self, elem: &Elem, general: &General) -> Props {
        if let Some(reason) = general.reason() {
            self.blame(|| format!("{} {reason}", elem.describe()));
        }
        general.finish(Kinds::ANY)
    }

    /// An element that is not streamable for a reason of its own.
    fn rejected(&mut self, elem: &Elem, reason: &str) -> Props {
        self.blame(|| format!("{} {reason}", elem.describe()));
        Props::roaming(Kinds::ANY)
    }

    /// The error for a construct that is declared to be streamable.
    fn failure(&mut self, elem: &Elem, message: &str) -> Error {
        let reason = self.reason.take().map(|r| format!(": {r}")).unwrap_or_default();
        elem.error("XTSE3430", format!("is not streamable: {message}{reason}"))
    }
}

/// Whether analysing must end, as opposed to an expression that fails
/// whenever it is evaluated.
fn is_fatal(error: &Error) -> bool {
    error.category() == ErrorCategory::Limit
}
