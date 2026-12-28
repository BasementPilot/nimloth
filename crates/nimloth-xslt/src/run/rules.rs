//! Template rules (§6): finding the rule for an item, built-in rules,
//! `xsl:apply-templates`, `xsl:apply-imports` and `xsl:next-match`.

use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::budget::digits_cost;
use nimloth_xdm::node::Axis;
use nimloth_xdm::node::construct::namespace_steps;
use nimloth_xdm::{Error, Item, Node, NodeKind, QName, Result, Sequence};
use nimloth_xpath::{Focus, Joining};

use super::candidates::RuleList;
use super::exec::Bases;
use super::tree::Out;
use super::{CurrentRule, Cx, Dynamic, Frame, Passed, Runtime, Tunnel};
use crate::ir::*;
use crate::profile::ProfileKind;

/// Which rules are considered.
#[derive(Clone, Copy)]
enum Range {
    All,
    /// Those after the current one.
    After(usize),
    /// Those of imported modules.
    Imported(usize),
}

/// How many names are remembered.
const NAMES: usize = 64;

/// The rules of modes for names, at places that depend on where the names are in memory. Documents
/// have each name once, and keeping it here means that no other gets its place. This saves
/// looking for names in a table that is safe against any names in documents.
#[derive(Default)]
pub(super) struct NamedRules(Vec<Option<NamedRule>>);

/// A mode and a name with the places of its rules.
type NamedRule = (usize, QName, Arc<RuleList>);

impl NamedRules {
    fn get(&mut self, mode: usize, name: &QName, find: impl FnOnce() -> Arc<RuleList>) -> Arc<RuleList> {
        if self.0.is_empty() {
            self.0.resize(NAMES, None);
        }
        // Memory is given out at multiples of 16.
        let Some(place) = self.0.get_mut((name.memory() / 16 + mode) % NAMES) else { return find() };
        match place {
            Some((m, n, rules)) if *m == mode && n.is_same_memory(name) => Arc::clone(rules),
            _ => {
                let rules = find();
                *place = Some((mode, name.clone(), Arc::clone(&rules)));
                rules
            }
        }
    }
}

impl Runtime {
    #[inline(never)]
    pub(super) fn apply_templates(
        self: &Rc<Self>,
        i: &ApplyTemplates,
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let mode = match i.mode {
            ModeRef::Named(mode) => mode,
            ModeRef::Current(package) => self.current_mode(cx, package),
        };
        if i.sort.is_empty() && self.may_read() {
            return self.apply_to_read(i, mode, cx, frame, out);
        }
        let value = match &i.select {
            Some(select) => self.sorted(select, &i.sort, cx, frame)?,
            None => self.sorted_children(&i.sort, cx, frame)?,
        };
        let passed = self.passed(&i.params, cx, frame)?;
        self.apply(&value, mode, &passed, &cx.for_call(i.streamable), out)
    }

    #[inline(never)]
    fn sorted_children(self: &Rc<Self>, sort: &[SortKey], cx: &Cx, frame: &mut Frame) -> Result<Sequence> {
        let children = context_node(cx)?.children().map(Item::Node).collect();
        self.sort(children, sort, cx, frame)
    }

    /// Applies templates to nodes that may be read one by one.
    #[inline(never)]
    fn apply_to_read(
        self: &Rc<Self>,
        i: &ApplyTemplates,
        mode: usize,
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let passed = self.passed(&i.params, cx, frame)?;
        let inner = cx.for_call(i.streamable);
        let Some(select) = &i.select else {
            let node = context_node(cx)?;
            return frame.lend(|join| self.apply_to_children(node, mode, &passed, &inner, join, out));
        };
        self.each(select, self.program.uses_size, cx, frame, &mut |item, position, size, frame| {
            let focus = Focus { item, position, size };
            frame.lend(|join| self.apply_to(focus, mode, &passed, &inner, join, out)).map(|()| false)
        })?;
        Ok(())
    }

    fn current_mode(&self, cx: &Cx, package: usize) -> usize {
        cx.dynamic.mode.unwrap_or_else(|| {
            let modes = self.program.packages.get(package).map(|p| &p.modes);
            modes.and_then(|m| m.get(&None)).copied().unwrap_or_default()
        })
    }

    /// Applies templates to all items of a sequence.
    #[inline(never)]
    pub fn apply(
        self: &Rc<Self>,
        items: &Sequence,
        mode: usize,
        passed: &Passed,
        cx: &Cx,
        out: &mut Out,
    ) -> Result<()> {
        self.check_stack()?;
        self.budget().spend_items(items.len())?;
        let size = items.len();
        // Siblings often have the same rule, and then the same context but for the focus.
        let mut last: Option<(Option<usize>, Rc<Dynamic>)> = None;
        for (index, item) in items.iter().enumerate() {
            self.check_typed(item, mode)?;
            let rule = self.find_rule(item, mode, Range::All)?;
            if rule.is_some_and(|rule| self.does_nothing(rule, mode)) {
                self.budget().spend(1)?;
                continue;
            }
            if rule.is_none() && self.is_skipped(item, mode) {
                continue;
            }
            let dynamic = match &last {
                Some((before, dynamic)) if *before == rule => Rc::clone(dynamic),
                _ => {
                    let dynamic = self.rule_context(rule, mode, &passed.tunnel, &cx.dynamic);
                    last = Some((rule, Rc::clone(&dynamic)));
                    dynamic
                }
            };
            let cx = Cx { focus: Some(Focus { item: item.clone(), position: index + 1, size }), dynamic };
            self.run_in(rule, mode, passed.clone(), &cx, Joining::alone(), out)?;
        }
        Ok(())
    }

    /// Whether the mode has nothing to do for an item without rule.
    fn is_skipped(&self, item: &Item, mode: usize) -> bool {
        let skips = |m: &Mode| m.no_match == NoMatch::DeepSkip && !m.warn_no_match;
        self.program.modes.get(mode).is_some_and(skips)
            && !matches!(item, Item::Node(node) if node.kind() == NodeKind::Document)
    }

    /// Whether the template of a rule has neither content nor anything to check.
    fn does_nothing(&self, rule: usize, mode: usize) -> bool {
        let rule = self.program.modes.get(mode).and_then(|m| m.rules.get(rule));
        rule.and_then(|r| self.program.templates.get(r.template)).is_some_and(Template::does_nothing)
    }

    /// Applies templates to one item.
    #[inline(never)]
    fn apply_to(
        self: &Rc<Self>,
        focus: Focus,
        mode: usize,
        passed: &Passed,
        cx: &Cx,
        join: Joining<'_>,
        out: &mut Out,
    ) -> Result<()> {
        self.check_typed(&focus.item, mode)?;
        let rule = self.find_rule(&focus.item, mode, Range::All)?;
        let cx = Cx { focus: Some(focus), dynamic: Rc::clone(&cx.dynamic) };
        self.run_rule(rule, mode, passed.clone(), &cx, join, out)
    }

    /// Applies templates to the children of a node.
    #[inline(never)]
    fn apply_to_children(
        self: &Rc<Self>,
        node: &Node,
        mode: usize,
        passed: &Passed,
        cx: &Cx,
        join: Joining<'_>,
        out: &mut Out,
    ) -> Result<()> {
        self.check_stack()?;
        self.each_child(node, join, &mut |item, position, size, join| {
            self.apply_to(Focus { item, position, size }, mode, passed, cx, join, out)
        })
    }

    /// `xsl:next-match` and `xsl:apply-imports`
    #[inline(never)]
    pub(super) fn next_rule(
        self: &Rc<Self>,
        passed: Passed,
        imports: bool,
        cx: &Cx,
        join: Joining<'_>,
        out: &mut Out,
    ) -> Result<()> {
        let name = if imports { "xsl:apply-imports" } else { "xsl:next-match" };
        let Some(rule) = cx.dynamic.rule else {
            return Err(Error::new("XTDE0560", format!("{name} is evaluated outside of a template rule")));
        };
        let Some(item) = cx.item().cloned() else {
            return Err(Error::new("XTDE0560", format!("{name} is evaluated without context item")));
        };
        let range = if imports { Range::Imported(rule.index) } else { Range::After(rule.index) };
        let found = self.find_rule(&item, rule.mode, range)?;
        self.run_rule(found, rule.mode, passed, cx, join, out)
    }

    /// `typed` of `xsl:mode` (§6.6.3)
    #[inline(never)]
    fn check_typed(&self, item: &Item, mode: usize) -> Result<()> {
        let typed = self.program.modes.get(mode).map_or(Typed::Unspecified, |m| m.typed);
        if typed == Typed::Unspecified {
            return Ok(());
        }
        let Item::Node(node) = item else { return Ok(()) };
        let element = match node.kind() {
            NodeKind::Element | NodeKind::Attribute => node.clone(),
            _ => return Ok(()),
        };
        let is_typed = element.document().is_typed()
            && element
                .type_annotation()
                .is_some_and(|t| !matches!(t.describe().as_str(), "xs:untyped" | "xs:untypedAtomic"));
        match typed {
            Typed::Forbidden if is_typed => Err(Error::new("XTTE3110", "the mode does not permit nodes with a type")),
            Typed::Required | Typed::Strict | Typed::Lax if !is_typed => {
                Err(Error::new("XTTE3100", "the mode does not permit nodes without type"))
            }
            _ => Ok(()),
        }
    }

    /// The best rule for an item, as its place in the rules of the mode.
    #[inline(never)]
    fn find_rule(self: &Rc<Self>, item: &Item, mode: usize, range: Range) -> Result<Option<usize>> {
        self.xpath.documents.without_reading(|| self.best_rule(item, mode, range))
    }

    #[inline(never)]
    fn best_rule(self: &Rc<Self>, item: &Item, mode: usize, range: Range) -> Result<Option<usize>> {
        let program = &self.program;
        let number = mode;
        let Some(mode) = program.modes.get(mode) else { return Ok(None) };
        let is_element = matches!(item, Item::Node(node) if node.kind() == NodeKind::Element);
        let general = if is_element { &mode.general } else { &mode.others };
        if general.is_empty() && (!is_element || mode.by_name.is_empty()) {
            return Ok(None);
        }
        let named = match item {
            Item::Node(node) if is_element && !mode.by_name.is_empty() => node.name().map(|n| {
                let find = || mode.by_name.get(n).cloned().unwrap_or_default();
                self.named_rules.borrow_mut().get(number, n, find)
            }),
            _ => None,
        };
        let node = if let Item::Node(node) = item { Some(node) } else { None };
        let (mut room, mut more) = (Vec::new(), Vec::new());
        let named = match &named {
            Some(named) => named.candidates(node, &mut room, self.budget())?,
            None => &[],
        };
        let general = general.candidates(node, &mut more, self.budget())?;
        let (mut a, mut b) = (named.iter().copied().peekable(), general.iter().copied().peekable());
        let bounds = match range {
            Range::Imported(index) => mode.rules.get(index).map(|r| (r.lowest, r.precedence)),
            _ => None,
        };
        let mut best: Option<usize> = None;
        loop {
            let next = match (a.peek(), b.peek()) {
                (Some(x), Some(y)) if x < y => a.next(),
                (Some(_), None) => a.next(),
                (_, Some(_)) => b.next(),
                (None, None) => break,
            };
            let Some(index) = next else { break };
            let Some(rule) = mode.rules.get(index) else { continue };
            match range {
                Range::All => {}
                Range::After(current) if index <= current => continue,
                Range::After(_) => {}
                Range::Imported(_) => match bounds {
                    Some((lowest, precedence)) if (lowest..precedence).contains(&rule.precedence) => {}
                    _ => continue,
                },
            }
            if let Some(found) = best.and_then(|b| mode.rules.get(b)) {
                // Only looks for rules that are just as good.
                if rule.precedence != found.precedence || rule.priority != found.priority {
                    break;
                }
                if rule.template == found.template || !self.rule_matches(rule, item)? {
                    continue;
                }
                let name = mode.name.as_ref().map(|n| n.lexical()).unwrap_or_else(|| "#unnamed".to_owned());
                let message = format!("several rules of the mode {name} match {}", item.describe());
                if mode.fail_on_multiple {
                    return Err(Error::new("XTDE0540", message));
                }
                self.warn(message);
                break;
            }
            if self.rule_matches(rule, item)? {
                best = Some(index);
                if !mode.fail_on_multiple && !mode.warn_multiple {
                    break;
                }
            }
        }
        Ok(best)
    }

    fn rule_matches(self: &Rc<Self>, rule: &Rule, item: &Item) -> Result<bool> {
        let test = || self.matches(&rule.pattern, item, &Frame::of(&mut []));
        match &self.profile {
            None => test(),
            Some(_) => self.measured((ProfileKind::Pattern, Arc::as_ptr(&rule.pattern) as usize), test),
        }
    }

    /// The context in which a rule is executed.
    #[inline(never)]
    fn rule_context(&self, rule: Option<usize>, mode: usize, tunnel: &Tunnel, dynamic: &Rc<Dynamic>) -> Rc<Dynamic> {
        let Some(current) = self.program.modes.get(mode) else { return Rc::clone(dynamic) };
        let index = rule.unwrap_or(current.rules.len());
        // A rule that is applied to the children as well has the same context there.
        let same = dynamic.rule.as_ref().is_some_and(|r| r.mode == mode && r.index == index)
            && dynamic.mode == Some(mode)
            && Rc::ptr_eq(&dynamic.tunnel, tunnel);
        if same {
            return Rc::clone(dynamic);
        }
        Rc::new(Dynamic {
            rule: Some(CurrentRule { mode, index }),
            mode: Some(mode),
            tunnel: Rc::clone(tunnel),
            ..(**dynamic).clone()
        })
    }

    /// Executes a rule, or the built-in one.
    #[inline(never)]
    fn run_rule(
        self: &Rc<Self>,
        rule: Option<usize>,
        mode: usize,
        passed: Passed,
        cx: &Cx,
        join: Joining<'_>,
        out: &mut Out,
    ) -> Result<()> {
        let dynamic = self.rule_context(rule, mode, &passed.tunnel, &cx.dynamic);
        let cx = Cx { focus: cx.focus.clone(), dynamic };
        self.run_in(rule, mode, passed, &cx, join, out)
    }

    /// The same in the context of the rule.
    #[inline(never)]
    fn run_in(
        self: &Rc<Self>,
        rule: Option<usize>,
        mode: usize,
        passed: Passed,
        cx: &Cx,
        join: Joining<'_>,
        out: &mut Out,
    ) -> Result<()> {
        let program = Arc::clone(&self.program);
        let Some(current) = program.modes.get(mode) else { return Ok(()) };
        match rule.and_then(|r| current.rules.get(r)) {
            Some(rule) => self.call_template(rule.template, passed, cx, join, out),
            None => self.built_in(current, mode, passed, cx, join, out),
        }
    }

    /// The built-in rules (§6.7).
    #[inline(never)]
    fn built_in(
        self: &Rc<Self>,
        declared: &Mode,
        mode: usize,
        passed: Passed,
        cx: &Cx,
        join: Joining<'_>,
        out: &mut Out,
    ) -> Result<()> {
        let Some(item) = cx.item().cloned() else { return Ok(()) };
        if declared.warn_no_match {
            self.warn(format!("no rule matches {}", told(&item)));
        }
        match (declared.no_match, &item) {
            (NoMatch::Fail, _) => {
                let name = declared.name.as_ref().map(|n| n.lexical()).unwrap_or_else(|| "#unnamed".to_owned());
                Err(Error::new("XTDE0555", format!("no rule of the mode {name} matches {}", told(&item))))
            }
            (NoMatch::DeepCopy, Item::Node(node)) => self.copy_node(node, true, true, &PRESERVE, None, out),
            (NoMatch::DeepCopy, _) => out.item(&item, self.budget()),
            (NoMatch::ShallowCopy, Item::Node(node)) => self.shallow_copy(node, mode, &passed, cx, join, out),
            (NoMatch::ShallowCopy, _) => out.item(&item, self.budget()),
            (NoMatch::DeepSkip, Item::Node(node)) if node.kind() == NodeKind::Document => {
                self.apply_to_children(node, mode, &passed, cx, join, out)
            }
            (NoMatch::DeepSkip, _) => Ok(()),
            (how, Item::Node(node)) => match node.kind() {
                NodeKind::Document | NodeKind::Element => {
                    if how == NoMatch::ShallowSkip {
                        let attributes: Sequence = node.axis(Axis::Attribute).map(Item::Node).collect();
                        self.apply(&attributes, mode, &passed, cx, out)?;
                    }
                    self.apply_to_children(node, mode, &passed, cx, join, out)
                }
                NodeKind::Text | NodeKind::Attribute if how == NoMatch::TextOnlyCopy => {
                    out.text(&node.string_value(), None)
                }
                _ => Ok(()),
            },
            (NoMatch::TextOnlyCopy | NoMatch::ShallowSkip, Item::Array(array)) => {
                // Like `apply-templates select="?*"` (§6.7).
                self.budget().spend_items(array.len())?;
                let items: Sequence = array.members().iter().flat_map(|member| member.iter().cloned()).collect();
                self.apply(&items, mode, &passed, cx, out)
            }
            (NoMatch::TextOnlyCopy, Item::Atomic(value)) => {
                self.budget().spend(digits_cost(value))?;
                out.text(&value.string_value(), None)
            }
            _ => Ok(()),
        }
    }

    #[inline(never)]
    fn shallow_copy(
        self: &Rc<Self>,
        node: &Node,
        mode: usize,
        passed: &Passed,
        cx: &Cx,
        mut join: Joining<'_>,
        out: &mut Out,
    ) -> Result<()> {
        let mut content = |out: &mut Out| -> Result<()> {
            let attributes: Sequence = node.axis(Axis::Attribute).map(Item::Node).collect();
            self.apply(&attributes, mode, passed, cx, out)?;
            self.apply_to_children(node, mode, passed, cx, join.lend(), out)
        };
        match node.kind() {
            NodeKind::Element => {
                let Some(name) = node.name() else { return Ok(()) };
                // Only an element with a tree of its own needs it.
                let (usual, outer) = match out {
                    Out::Tree(_) => (None, None),
                    _ => (node.base_uri_within(self.budget())?, node.outer_base_uri_within(self.budget())?),
                };
                let base = Bases { usual: usual.as_deref(), of_attribute: outer.as_deref() };
                self.construct(name, true, &PRESERVE, base, out, &mut |out| {
                    match out {
                        Out::Tree(tree) => tree.scope_of(node, self.budget())?,
                        _ => {
                            let namespaces = node.in_scope_namespaces();
                            self.budget().spend(namespace_steps(namespaces.len()))?;
                            for (prefix, uri) in namespaces {
                                out.namespace(prefix.as_deref(), &uri)?;
                            }
                        }
                    }
                    content(out)
                })
            }
            NodeKind::Document => {
                // In a tree its children take its place, without a tree in between.
                if let Out::Tree(tree) = out {
                    let outer = tree.begin_document(node);
                    let result = content(out);
                    if let Out::Tree(tree) = out {
                        tree.end_document(outer);
                    }
                    return result;
                }
                let mut own = Out::document(node.base_uri_within(self.budget())?.as_deref());
                if let Out::Tree(tree) = &mut own {
                    tree.copy_entities(node);
                }
                content(&mut own)?;
                out.sequence(&own.finish()?, self.budget())
            }
            _ => self.copy_node(node, true, true, &PRESERVE, None, out),
        }
    }
}

/// The context item, which must be a node.
fn context_node(cx: &Cx) -> Result<&Node> {
    match cx.item() {
        Some(Item::Node(node)) => Ok(node),
        Some(_) => Err(Error::new("XTTE0510", "the context item is not a node")),
        None => Err(Error::new("XTTE0510", "there is no context item")),
    }
}

/// Built-in rules keep the types of what they copy.
static PRESERVE: Validate = Validate { how: Validation::Preserve, schema: None };

/// An item as messages name it.
fn told(item: &Item) -> String {
    match item.as_node().and_then(|node| Some((node.kind(), node.name()?))) {
        Some((kind, name)) => format!("the {} '{}'", kind.name(), name.lexical()),
        None => item.describe(),
    }
}
