//! Indentation of documents that come node by node (Serialization 3.1 §5.1.4,
//! §7.4.3).
//!
//! Whether the children of an element are indented depends on all of them:
//! white space must not get next to text, and without child elements it is content
//! itself. What follows the start of an element is looked at up to a limit. If there are
//! elements and neither text nor anything else that forbids it, the children are indented,
//! until such a thing comes after all. So it does not matter whether a document is in memory
//! or comes in parts.
//!
//! What follows a place whose white space is not decided is written as well, but waits
//! here until it is.

use std::collections::VecDeque;
use std::ops::Range;

use nimloth_xdm::Result;

/// How much is looked at: the bytes of text, and [`NODE`] for each node.
const AHEAD: usize = 1 << 18;
pub(super) const NODE: usize = 64;

/// What is known about an element when it starts.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Element {
    /// Whether a `meta` element is written as its first child.
    pub meta: bool,
    /// Whether white space matters in it and all elements in it.
    pub sealed: bool,
    /// The same by `xml:space`, which elements in it can change.
    pub preserve: bool,
    /// Whether white space matters in it, but not in the elements in it.
    pub mixed: bool,
    /// Whether nothing may be indented next to it.
    pub inline: bool,
}

/// White space that may be part of a text node with something else.
pub(super) struct Space {
    pub text: String,
    pub unescaped: Vec<Range<usize>>,
    /// Whether it is written as CDATA sections.
    pub cdata: bool,
}

struct Open {
    element: Element,
    /// The amount that came before its content.
    start: usize,
    /// Its number among those that were undecided.
    number: usize,
    /// Whether it has a child element.
    parent: bool,
    indented: Option<bool>,
}

/// What a place gets, depending on whether the children of its element are indented.
enum Mark {
    /// If they are, a new line with this depth.
    Line(usize),
    /// If they are not, the white space that the document has, as it is written.
    Space(Result<String>),
}

/// Decides for elements whether their children are indented.
#[derive(Default)]
pub(super) struct Layout {
    open: Vec<Open>,
    /// The depths of those elements that are not decided.
    undecided: VecDeque<usize>,
    /// The decisions about elements, from the one with the number `first`.
    decisions: VecDeque<Option<bool>>,
    first: usize,
    /// The places that are not decided, with the numbers of their elements.
    marks: VecDeque<(usize, usize, Mark)>,
    /// What is written from the first of them on.
    ahead: String,
    /// How much of it was passed on.
    passed: usize,
    /// Whether a decision was made that the marks do not know.
    news: bool,
    held: Vec<Space>,
    amount: usize,
    /// Whether the last event was text.
    in_text: bool,
}

impl Layout {
    /// What is known about the innermost element.
    pub fn innermost(&self) -> Option<Element> {
        self.open.last().map(|o| o.element)
    }

    /// Whether the children of the innermost element are indented, if that is decided.
    pub fn indented(&self) -> Option<bool> {
        self.open.last().map_or(Some(false), |o| o.indented)
    }

    /// Whether what is written has to wait.
    pub fn waits(&self) -> bool {
        !self.marks.is_empty()
    }

    /// What waits. It must be given back to [`Layout::put_back`].
    pub fn take_ahead(&mut self) -> String {
        std::mem::take(&mut self.ahead)
    }

    pub fn put_back(&mut self, ahead: String) {
        self.ahead = ahead;
    }

    /// Marks a place for a new line.
    pub fn line(&mut self, depth: usize) {
        self.mark(Mark::Line(depth));
    }

    /// Marks a place for white space of the document.
    pub fn space(&mut self, written: Result<String>) {
        self.mark(Mark::Space(written));
    }

    fn mark(&mut self, mark: Mark) {
        let number = self.open.last().map_or(0, |o| o.number);
        self.marks.push_back((self.ahead.len(), number, mark));
    }

    /// Keeps white space until it is known what comes next.
    pub fn hold(&mut self, space: Space) {
        self.held.push(space);
    }

    pub fn take_held(&mut self) -> Vec<Space> {
        std::mem::take(&mut self.held)
    }

    /// Counts text.
    pub fn text(&mut self, length: usize) {
        let goes_on = std::mem::replace(&mut self.in_text, true);
        self.grow(if goes_on { length } else { NODE + length });
    }

    /// The next text is in another node.
    pub fn end_text(&mut self) {
        self.in_text = false;
    }

    /// The innermost element has a child element.
    pub fn child(&mut self) {
        if let Some(open) = self.open.last_mut() {
            open.parent = true;
        }
    }

    /// An element starts.
    pub fn start(&mut self, element: Element) {
        self.child();
        let may = !element.sealed && !element.preserve && !element.mixed;
        let number = self.first + self.decisions.len();
        if may {
            self.undecided.push_back(self.open.len());
            self.decisions.push_back(None);
        }
        let indented = (!may).then_some(false);
        self.open.push(Open { element, start: self.amount, number, parent: false, indented });
    }

    /// All children of the innermost element are known.
    pub fn complete(&mut self) {
        if self.open.last().is_some_and(|o| o.indented.is_none()) {
            self.undecided.pop_back();
            self.decide(self.open.len() - 1);
        }
    }

    pub fn end(&mut self) {
        self.open.pop();
    }

    /// Something in the innermost element forbids indentation.
    pub fn forbid(&mut self) {
        let Some(open) = self.open.last_mut() else { return };
        match open.indented {
            None => {
                open.parent = false;
                self.undecided.pop_back();
                self.decide(self.open.len() - 1);
            }
            Some(_) => open.indented = Some(false),
        }
    }

    /// Whoever has seen enough is decided.
    pub fn grow(&mut self, amount: usize) {
        self.amount += amount;
        while let Some(depth) = self.undecided.front().copied() {
            if self.open.get(depth).is_none_or(|o| o.start + AHEAD > self.amount) {
                return;
            }
            self.undecided.pop_front();
            self.decide(depth);
        }
    }

    /// Its children are indented if there are elements among them.
    fn decide(&mut self, depth: usize) {
        let Some(open) = self.open.get_mut(depth) else { return };
        let indent = open.parent;
        open.indented = Some(indent);
        if let Some(decision) = self.decisions.get_mut(open.number - self.first) {
            *decision = Some(indent);
        }
        self.news = true;
    }

    /// Passes on what does not have to wait any more.
    pub fn pass_on(&mut self, out: &mut String) -> Result<()> {
        if !std::mem::replace(&mut self.news, false) {
            return Ok(());
        }
        while let Some((place, number, _)) = self.marks.front() {
            let decision = self.decisions.get(number - self.first).copied().flatten();
            out.push_str(self.ahead.get(self.passed..*place).unwrap_or_default());
            self.passed = *place;
            let Some(indent) = decision else { break };
            match self.marks.pop_front() {
                Some((_, _, Mark::Line(depth))) if indent => new_line(depth, out),
                Some((_, _, Mark::Space(text))) if !indent => out.push_str(&text?),
                _ => {}
            }
        }
        if self.marks.is_empty() {
            out.push_str(self.ahead.get(self.passed..).unwrap_or_default());
            self.ahead.clear();
            self.passed = 0;
            if self.undecided.is_empty() {
                self.first += self.decisions.len();
                self.decisions.clear();
            }
        } else if self.passed > AHEAD {
            // Only in documents with very many levels there is always something that waits.
            self.ahead.drain(..self.passed);
            for (place, ..) in &mut self.marks {
                *place -= self.passed;
            }
            self.passed = 0;
        }
        Ok(())
    }
}

/// Starts a new line.
pub(super) fn new_line(depth: usize, out: &mut String) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str("  ");
    }
}
