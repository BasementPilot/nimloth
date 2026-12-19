//! Indentation of documents that come node by node (Serialization 3.1 §5.1.4,
//! §7.4.3).
//!
//! Whether the children of an element are indented depends on all of them:
//! white space must not get next to text. What follows the start of an element is
//! looked at up to a limit. If there is neither text nor anything else
//! that forbids it, the children are indented, until such a thing comes after all. So it
//! does not matter whether a document is in memory or comes in parts.

use std::collections::VecDeque;

use nimloth_xdm::{Node, NodeKind};

/// How much is looked at: the bytes of text, and [`NODE`] for each node.
const AHEAD: usize = 1 << 18;
const NODE: usize = 64;

/// A part of a document.
#[derive(Clone, Debug)]
pub(super) enum Event {
    /// The start of an element, with what matters from its surroundings.
    Start(Node, Element),
    End,
    /// A text node, or a part of one.
    Text(Node),
    /// A comment or processing instruction.
    Other(Node),
}

/// What is known about an element when it starts.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Element {
    /// Whether a `meta` element is written as its first child.
    pub meta: bool,
    /// Whether its children may be indented as far as it is concerned.
    pub indentable: bool,
    /// Whether white space matters in it and all elements in it.
    pub preserve: bool,
    /// Whether nothing may be indented next to it.
    pub inline: bool,
}

/// What is to be written.
pub(super) enum Output {
    /// An element with whether its children are indented.
    Start(Node, bool, Element),
    /// The children of the innermost element are not indented from here on.
    Mixed,
    Event(Event),
}

struct Open {
    element: Element,
    /// The amount that came before its content.
    start: usize,
    /// Its number in all that came.
    number: usize,
    indented: Option<bool>,
}

/// Decides for elements whether their children are indented.
#[derive(Default)]
pub(super) struct Layout {
    /// Whether the rules of HTML apply.
    html: bool,
    open: Vec<Open>,
    /// The depths of those elements that are not decided.
    undecided: VecDeque<usize>,
    /// What waits for decisions, and how much was before that.
    waiting: VecDeque<Output>,
    /// Which starts in it are decided.
    decided: VecDeque<bool>,
    passed: usize,
    /// White space that may be part of a text node with something else.
    held: Vec<Node>,
    amount: usize,
    /// Whether the last event was text.
    in_text: bool,
}

impl Layout {
    pub fn new(html: bool) -> Self {
        Self { html, ..Self::default() }
    }

    /// What is known about the innermost element.
    pub fn innermost(&self) -> Option<Element> {
        self.open.last().map(|o| o.element)
    }

    /// Takes the next part of the document.
    pub fn push(&mut self, event: Event) {
        match event {
            Event::Text(node) => {
                let text = node.string_value_cow();
                let (is_space, length) = (text.trim().is_empty(), text.len());
                if is_space && self.open.last().is_some_and(|o| o.indented != Some(false)) {
                    self.held.push(node);
                    return;
                }
                if !is_space {
                    self.forbid();
                }
                self.release();
                self.text(node, length);
            }
            Event::Start(node, element) => {
                if element.inline {
                    self.forbid();
                }
                self.release();
                self.in_text = false;
                let attributes: usize = node.attributes().map(|a| NODE + a.string_value_cow().len()).sum();
                let may = element.indentable && !element.preserve;
                if may {
                    self.undecided.push_back(self.open.len());
                }
                let number = self.passed + self.waiting.len();
                self.open.push(Open { element, start: self.amount, number, indented: (!may).then_some(false) });
                self.add(Output::Start(node, false, element), !may);
                self.grow(NODE + attributes);
            }
            Event::Other(node) => {
                if self.html && node.kind() == NodeKind::ProcessingInstruction {
                    self.forbid();
                }
                self.release();
                self.in_text = false;
                let length = node.string_value_cow().len();
                self.add(Output::Event(Event::Other(node)), true);
                self.grow(NODE + length);
            }
            Event::End => {
                self.release();
                self.in_text = false;
                if self.open.last().is_some_and(|o| o.indented.is_none()) {
                    self.undecided.pop_back();
                    self.decide(self.open.len() - 1, true);
                }
                self.open.pop();
                self.add(Output::Event(Event::End), true);
            }
        }
    }

    /// The next part that can be written.
    pub fn pop(&mut self) -> Option<Output> {
        if !*self.decided.front()? {
            return None;
        }
        self.decided.pop_front();
        self.passed += 1;
        self.waiting.pop_front()
    }

    fn add(&mut self, output: Output, decided: bool) {
        self.waiting.push_back(output);
        self.decided.push_back(decided);
    }

    fn text(&mut self, node: Node, length: usize) {
        let amount = if std::mem::replace(&mut self.in_text, true) { length } else { NODE + length };
        self.add(Output::Event(Event::Text(node)), true);
        self.grow(amount);
    }

    fn release(&mut self) {
        for node in std::mem::take(&mut self.held) {
            let length = node.string_value_cow().len();
            self.text(node, length);
        }
    }

    /// Something in the innermost element forbids indentation.
    fn forbid(&mut self) {
        let Some(open) = self.open.last_mut() else { return };
        match open.indented {
            None => {
                self.undecided.pop_back();
                self.decide(self.open.len() - 1, false);
            }
            Some(true) => {
                open.indented = Some(false);
                self.add(Output::Mixed, true);
            }
            Some(false) => {}
        }
    }

    /// Whoever has seen enough is decided.
    fn grow(&mut self, amount: usize) {
        self.amount += amount;
        while let Some(depth) = self.undecided.front().copied() {
            if self.open.get(depth).is_none_or(|o| o.start + AHEAD > self.amount) {
                return;
            }
            self.undecided.pop_front();
            self.decide(depth, true);
        }
    }

    fn decide(&mut self, depth: usize, indent: bool) {
        let Some(open) = self.open.get_mut(depth) else { return };
        open.indented = Some(indent);
        let place = open.number - self.passed;
        if let (Some(Output::Start(_, indented, _)), Some(decided)) =
            (self.waiting.get_mut(place), self.decided.get_mut(place))
        {
            (*indented, *decided) = (indent, true);
        }
    }
}
