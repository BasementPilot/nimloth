//! Executing instructions.

use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use nimloth_xdm::budget::{atomic_cost, digits_cost};
use nimloth_xdm::chars::{is_ncname, trim_xml_whitespace};
use nimloth_xdm::node::Axis;
use nimloth_xdm::node::construct::namespace_steps;
use nimloth_xdm::{AtomicValue, Error, Item, Node, NodeKind, Origin, QName, Result, Sequence, XdmMap, namespaces};
use nimloth_xpath::{Host, Joining, PartSink};

use super::tree::{CopyMode, Out, XSLT, check_copy, copy_alone};
use super::{Cx, Frame, MessageRecord, Passed, Runtime, is_fatal};
use crate::ir::*;
use crate::output::ItemFlow;
use crate::tree::expand;

const XMLNS: &str = "http://www.w3.org/2000/xmlns/";

/// A part of a string, and its groups if it matches a regular expression.
type Part = (String, Option<Rc<Vec<String>>>);

/// How a sequence constructor ended.
pub(crate) enum Flow {
    Normal,
    /// `xsl:next-iteration` with its parameters.
    Next(Vec<(QName, Sequence)>),
    /// `xsl:break`
    Break,
    /// The last instruction of a template is the call of another one, which
    /// is left to [`Runtime::call_template`].
    Call(Box<LastCall>),
}

/// A call that is the last thing that a template does.
pub(crate) struct LastCall {
    pub template: usize,
    pub passed: Passed,
    pub cx: Cx,
    /// Where the instruction is.
    pub place: Option<Arc<Origin>>,
}

/// The base URI of an element that is constructed on its own.
#[derive(Clone, Copy)]
pub(super) struct Bases<'a> {
    pub usual: Option<&'a str>,
    /// What `xml:base` is relative to, if the element gets it.
    pub of_attribute: Option<&'a str>,
}

impl<'a> Bases<'a> {
    fn of(base: Option<&'a str>) -> Self {
        Self { usual: base, of_attribute: base }
    }
}

impl Runtime {
    /// Executes a sequence constructor.
    #[inline(never)]
    pub fn exec(self: &Rc<Self>, body: &[Instr], cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<Flow> {
        self.exec_until_call(body, cx, frame, out, false)
    }

    /// Like [`Runtime::exec`]. With `leave_call` the body is that of a
    /// template, and a call at its end is not executed.
    #[inline(never)]
    pub fn exec_until_call(
        self: &Rc<Self>,
        body: &[Instr],
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
        leave_call: bool,
    ) -> Result<Flow> {
        self.check_stack()?;
        self.budget().spend(body.len() as u64)?;
        let mut place = None;
        self.exec_all(body, cx, frame, (out, leave_call), &mut place).map_err(|e| match place {
            Some(place) => e.with_origin(place),
            None => e,
        })
    }

    /// The instructions of [`Runtime::exec`]. `place` is where the last one
    /// is.
    #[inline(always)]
    fn exec_all<'b>(
        self: &Rc<Self>,
        body: &'b [Instr],
        cx: &Cx,
        frame: &mut Frame,
        (out, leave_call): (&mut Out, bool),
        place: &mut Option<&'b Arc<Origin>>,
    ) -> Result<Flow> {
        for (index, instruction) in body.iter().enumerate() {
            let leave_call = leave_call && index + 1 == body.len();
            match instruction {
                Instr::At(origin) => *place = Some(origin),
                Instr::Text(text) => out.text(text, None)?,
                Instr::EmptyString => out.item(&Item::Atomic(AtomicValue::string("")), self.budget())?,
                Instr::Sequence(xp) if self.may_read() || matches!(out, Out::Parts(_)) => {
                    self.write_each(xp, cx, frame, out)?;
                }
                Instr::Sequence(xp) => {
                    let value = self.eval(xp, cx, frame)?;
                    out.sequence(&value, self.budget())?;
                }
                Instr::Variable(variable) => {
                    let value = match self.value(&variable.1, cx, frame) {
                        // A circularity is none if nothing needs the value.
                        Err(e) if e.is("XTDE0640") && !variable.2.load(Ordering::Relaxed) => Sequence::empty(),
                        value => value?,
                    };
                    if let Some(place) = frame.get_mut(variable.0) {
                        *place = value;
                    }
                }
                Instr::Choose(branches) => {
                    if let Some(branch) = self.choose(branches, cx, frame)? {
                        match self.exec_until_call(branch, cx, frame, out, leave_call)? {
                            Flow::Normal => {}
                            other => return Ok(other),
                        }
                    }
                }
                Instr::Block(body) => {
                    self.exec(body, cx, frame, out)?;
                }
                Instr::NextIteration(params) => return Ok(Flow::Next(self.passed(params, cx, frame)?.plain)),
                Instr::Break(content) => {
                    let value = self.content(content, cx, frame)?;
                    out.sequence(&value, self.budget())?;
                    return Ok(Flow::Break);
                }
                Instr::Try(instruction) => match self.try_catch(instruction, *place, cx, frame, out)? {
                    Flow::Normal => {}
                    other => return Ok(other),
                },
                Instr::Conditional(parts) => match self.conditional(parts, cx, frame, out)? {
                    Flow::Normal => {}
                    other => return Ok(other),
                },
                Instr::Failure(error) => return Err(error.clone()),
                Instr::CallTemplate(i) if leave_call => {
                    return self.last_call((i.0, &i.1, i.2), *place, cx, frame);
                }
                other => self.instruction(other, cx, frame, out)?,
            }
        }
        Ok(Flow::Normal)
    }

    #[inline(never)]
    fn last_call(
        self: &Rc<Self>,
        (symbol, params, streamable): (usize, &[WithParam], bool),
        place: Option<&Arc<Origin>>,
        cx: &Cx,
        frame: &mut Frame,
    ) -> Result<Flow> {
        let passed = self.passed(params, cx, frame)?;
        let template = self.program.template_symbols.get(symbol).copied().unwrap_or(usize::MAX);
        let place = place.cloned();
        Ok(Flow::Call(Box::new(LastCall { template, passed, cx: cx.for_call(streamable), place })))
    }

    #[inline(never)]
    fn choose<'b>(
        self: &Rc<Self>,
        branches: &'b [(Option<Xp>, Body)],
        cx: &Cx,
        frame: &Frame,
    ) -> Result<Option<&'b Body>> {
        for (test, body) in branches {
            let chosen = match test {
                Some(test) => self.test(test, cx, frame)?,
                None => true,
            };
            if chosen {
                return Ok(Some(body));
            }
        }
        Ok(None)
    }

    /// Instructions that always go on with the next one.
    fn instruction(self: &Rc<Self>, instruction: &Instr, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        match instruction {
            Instr::TextTemplate(avt) => {
                let text = self.avt(avt, cx, frame)?;
                out.text(&text, None)
            }
            Instr::ValueOf(i) => self.value_of(i, cx, frame, &mut |text| out.text(text, None)),
            Instr::Unescaped(text) => self.unescaped(text, cx, frame, out),
            Instr::LiteralElement(i) => self.literal_element(i, cx, frame, out),
            Instr::Element(i) => self.element(i, cx, frame, out),
            Instr::Attribute(i) => self.attribute(i, cx, frame, out),
            Instr::Namespace(i) => self.namespace(&i.0, &i.1, cx, frame, out),
            Instr::Comment(content) => self.comment(content, cx, frame, out),
            Instr::ProcessingInstruction(i) => self.processing_instruction(i, cx, frame, out),
            Instr::Document(i) => self.document(&i.0, &i.1, (i.2.as_deref().map(str::to_owned), None), cx, frame, out),
            Instr::Copy(i) => self.copy(i, cx, frame, out),
            Instr::CopyOf(i) => self.copy_of(i, cx, frame, out),
            Instr::ApplyTemplates(i) => self.apply_templates(i, cx, frame, out),
            Instr::ApplyImports(_) | Instr::NextMatch(_) | Instr::CallTemplate(_) => {
                self.call(instruction, cx, frame, out)
            }
            Instr::ForEach(i) => self.for_each(i, cx, frame, out),
            Instr::ForEachGroup(i) => self.for_each_group(i, cx, frame, out),
            Instr::Iterate(i) => self.iterate(i, cx, frame, out),
            Instr::Fork(body) => self.fork(body, cx, frame, out),
            Instr::Number(i) => self.number(i, cx, frame, out),
            Instr::PerformSort(i) => self.perform_sort(&i.0, &i.1, cx, frame, out),
            Instr::AnalyzeString(i) => self.analyze_string(i, cx, frame, out),
            Instr::Message(message) => self.message(message, "XTMM9000", false, cx, frame),
            Instr::Assert(i) => {
                if self.assertions && !self.holds(&i.test, cx, frame)? {
                    return self.message(&i.message, "XTMM9001", true, cx, frame);
                }
                Ok(())
            }
            Instr::ResultDocument(i) => self.result_document(i, cx, frame),
            Instr::Evaluate(i) => self.evaluate(i, cx, frame, out),
            Instr::SourceDocument(i) => self.source_document(i, cx, frame, out),
            Instr::Merge(i) => self.merge(i, cx, frame, out),
            Instr::Map(body) => self.map(body, cx, frame, out),
            Instr::MapEntry(i) => self.map_entry(&i.0, &i.1, cx, frame, out),
            Instr::WherePopulated(body) => self.where_populated(body, cx, frame, out),
            _ => Ok(()),
        }
    }

    /// Instructions that execute templates with parameters.
    #[inline(never)]
    fn call(self: &Rc<Self>, instruction: &Instr, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let (params, streamable) = match instruction {
            Instr::ApplyImports(i) | Instr::NextMatch(i) => (&i.0, i.1),
            Instr::CallTemplate(i) => (&i.1, i.2),
            _ => return Ok(()),
        };
        let passed = self.passed(params, cx, frame)?;
        let cx = cx.for_call(streamable);
        match instruction {
            Instr::CallTemplate(i) => {
                let index = self.program.template_symbols.get(i.0).copied().unwrap_or(usize::MAX);
                frame.lend(|join| self.call_template(index, passed, &cx, join, out))
            }
            _ => {
                let imports = matches!(instruction, Instr::ApplyImports(_));
                frame.lend(|join| self.next_rule(passed, imports, &cx, join, out))
            }
        }
    }

    #[inline(never)]
    fn perform_sort(
        self: &Rc<Self>,
        content: &Content,
        keys: &[SortKey],
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let value = self.content(content, cx, frame)?;
        let sorted = self.sort(value, keys, cx, frame)?;
        out.sequence(&sorted, self.budget())
    }

    #[inline(never)]
    fn where_populated(self: &Rc<Self>, body: &Body, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let value = self.body(body, cx, frame)?;
        for item in value.iter().filter(|i| is_populated(i)) {
            out.item(item, self.budget())?;
        }
        Ok(())
    }

    /// An error in the test of an assertion makes it fail (§23.2).
    #[inline(never)]
    fn holds(self: &Rc<Self>, test: &Xp, cx: &Cx, frame: &mut Frame) -> Result<bool> {
        match self.test(test, cx, &frame.joined(Joining::alone())) {
            Err(e) if is_fatal(&e) => Err(e),
            other => Ok(other.unwrap_or(false)),
        }
    }

    /// Like [`Runtime::simple`], without copying the string of a single item.
    pub fn simple_of<'v>(self: &Rc<Self>, value: &'v Sequence, separator: &str) -> Result<Cow<'v, str>> {
        let budget = self.budget();
        let text = match value.as_slice() {
            [] => return Ok(Cow::Borrowed("")),
            [Item::Node(node)] if node.kind() == NodeKind::Text => node.string_value_cow_within(budget)?,
            [Item::Node(node)] if !node.document().is_typed() => {
                let text = node.string_value_cow_within(budget)?;
                budget.spend(1)?;
                budget.spend_text(text.len())?;
                budget.spend_text(text.len())?;
                text
            }
            [Item::Atomic(value)] => {
                budget.spend(1 + atomic_cost(value))?;
                let text = value.string_value_cow();
                budget.spend_text(text.len())?;
                text
            }
            _ => return self.simple(value, separator).map(Cow::Owned),
        };
        self.xpath.limits.check_string_length(text.len())?;
        Ok(text)
    }

    /// The string for a node with simple content (§5.7.2).
    #[inline(never)]
    pub fn simple(self: &Rc<Self>, value: &Sequence, separator: &str) -> Result<String> {
        let mut text = Simple::default();
        for item in value.iter() {
            self.add_simple(&mut text, item, separator)?;
        }
        Ok(text.finish())
    }

    /// Adds an item to the string for a node with simple content.
    pub(super) fn add_simple(&self, text: &mut Simple, item: &Item, separator: &str) -> Result<()> {
        if let Item::Node(node) = item {
            if node.kind() == NodeKind::Text {
                let content = node.string_value_cow_within(self.budget())?;
                if content.is_empty() {
                    return Ok(());
                }
                if !text.after_text {
                    text.separate(separator);
                }
                text.out.push_str(&content);
                text.after_text = true;
                text.started = true;
                return self.xpath.limits.check_string_length(text.out.len());
            }
        }
        text.after_text = false;
        if let Item::Node(node) = item {
            if !node.document().is_typed() {
                // As its value, without making one.
                let content = node.string_value_cow_within(self.budget())?;
                self.budget().spend(1)?;
                self.budget().spend_text(content.len())?;
                self.budget().spend_text(content.len())?;
                text.separate(separator);
                text.started = true;
                text.out.push_str(&content);
                return self.xpath.limits.check_string_length(text.out.len());
            }
        }
        for atom in self.atomize(&Sequence::one(item.clone()))? {
            text.separate(separator);
            text.started = true;
            let content = atom.string_value_cow();
            self.budget().spend_text(content.len())?;
            text.out.push_str(&content);
        }
        self.xpath.limits.check_string_length(text.out.len())
    }

    /// Writes the items of an expression one by one.
    #[inline(never)]
    fn write_each(self: &Rc<Self>, xp: &Xp, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        if let Out::Parts(flow) = out {
            return self.write_parts(xp, cx, frame, flow);
        }
        self.each(xp, false, cx, frame, &mut |item, _, _, _| {
            self.budget().spend(1)?;
            out.item(&item, self.budget())?;
            self.settle().map(|()| false)
        })?;
        Ok(())
    }

    /// Writes the value of an expression to a result as it comes.
    #[inline(never)]
    fn write_parts(self: &Rc<Self>, xp: &Xp, cx: &Cx, frame: &Frame, flow: &mut ItemFlow) -> Result<()> {
        let (expression, variables, package) = match xp {
            Xp::Failure(error) => return Err(error.clone()),
            Xp::Expression(expression, variables, package) => (expression, variables, *package),
        };
        if let Some(value) = expression.constant() {
            return value.iter().try_for_each(|item| flow.item(item));
        }
        let host: Rc<dyn Host> = Rc::clone(self) as Rc<dyn Host>;
        let previous = self.current.replace(Rc::clone(&cx.dynamic));
        let package = self.package.replace(package);
        let result = frame.lend(|join| {
            let variable = |index| self.variable(variables, index, frame);
            expression.pass_on_hosted(&self.xpath, &host, cx.focus.as_ref(), cx.item(), (&variable, join), flow)
        });
        self.current.replace(previous);
        self.package.set(package);
        // Errors of a document that is read count more.
        self.settle()?;
        result
    }

    /// The string of `select` or of a sequence constructor; the items of
    /// the first are separated by spaces unless there is another separator.
    #[inline(never)]
    fn simple_content(
        self: &Rc<Self>,
        content: &Content,
        separator: Option<&str>,
        cx: &Cx,
        frame: &mut Frame,
    ) -> Result<String> {
        let default = if matches!(content, Content::Select(_)) { " " } else { "" };
        self.simple_select(content, separator.unwrap_or(default), cx, frame)
    }

    /// Text with `disable-output-escaping`, which has no effect in temporary
    /// output state (§26.2).
    #[inline(never)]
    fn unescaped(self: &Rc<Self>, text: &Instr, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        if cx.dynamic.temporary {
            return match text {
                Instr::Text(text) => out.text(text, None),
                other => self.instruction(other, cx, frame, out),
            };
        }
        match text {
            Instr::Text(text) => out.unescaped_text(text),
            Instr::TextTemplate(avt) => out.unescaped_text(&self.avt(avt, cx, frame)?),
            Instr::ValueOf(i) => self.value_of(i, cx, frame, &mut |text| out.unescaped_text(text)),
            _ => Ok(()),
        }
    }

    #[inline(never)]
    fn value_of(
        self: &Rc<Self>,
        i: &ValueOf,
        cx: &Cx,
        frame: &mut Frame,
        write: &mut dyn FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        let separator = self.optional_avt(&i.separator, cx, frame)?;
        if i.first && matches!(i.content, Content::Select(_)) {
            let value = self.content(&i.content, cx, frame)?;
            let atoms = self.atomize(&value.first().cloned().map(Sequence::one).unwrap_or_default())?;
            return write(&atoms.first().map(AtomicValue::string_value_cow).unwrap_or_default());
        }
        match &i.content {
            Content::Select(select) if !self.may_read() => {
                let value = self.eval(select, cx, frame)?;
                write(&self.simple_of(&value, separator.as_deref().unwrap_or(" "))?)
            }
            content => write(&self.simple_content(content, separator.as_deref(), cx, frame)?),
        }
    }

    /// Constructs an element: in the tree that is being written, or on its
    /// own if it is an item or has to be validated.
    pub(super) fn construct(
        self: &Rc<Self>,
        name: &QName,
        inherit: bool,
        validate: &Validate,
        base: Bases<'_>,
        out: &mut Out,
        content: &mut dyn FnMut(&mut Out) -> Result<()>,
    ) -> Result<()> {
        let preserve = matches!(validate.how, Validation::Preserve);
        if !validates(validate) && matches!(out, Out::Tree(_)) {
            if let Out::Tree(tree) = out {
                tree.start(name, inherit, preserve)?;
            }
            content(out)?;
            if let Out::Tree(tree) = out {
                tree.end()?;
            }
            return Ok(());
        }
        self.construct_apart(name, inherit, validate, base, out, content)
    }

    /// Constructs an element that is not a part of the tree that is being
    /// written.
    #[inline(never)]
    fn construct_apart(
        self: &Rc<Self>,
        name: &QName,
        inherit: bool,
        validate: &Validate,
        base: Bases<'_>,
        out: &mut Out,
        content: &mut dyn FnMut(&mut Out) -> Result<()>,
    ) -> Result<()> {
        let keeps_types = !matches!(validate.how, Validation::Strip);
        let validates = keeps_types && !matches!(validate.how, Validation::Preserve);
        let mut own = Out::element(base.usual);
        if let Out::Tree(tree) = &mut own {
            tree.outer_base(base.of_attribute);
            if let Out::Held(held) = out {
                let (sink, size) = held.meter();
                tree.write_to(sink, size);
            }
            tree.start(name, inherit, keeps_types)?;
        }
        content(&mut own)?;
        if let Out::Tree(tree) = &mut own {
            tree.end()?;
        }
        for item in own.finish()?.iter() {
            match item {
                Item::Node(node) if validates => {
                    out.item(&Item::Node(self.validate(node, validate)?), self.budget())?
                }
                item => out.item(item, self.budget())?,
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn literal_element(self: &Rc<Self>, i: &LiteralElement, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        self.construct(&i.name, i.inherit, &i.validate, Bases::of(i.base.as_deref()), out, &mut |out| {
            // The default namespace of another vocabulary.
            let is_foreign = |prefix: &Option<Arc<str>>| prefix.is_none() && i.name.namespace().is_none();
            match out {
                Out::Tree(tree) if !i.namespaces.iter().any(|(prefix, _)| is_foreign(prefix)) => {
                    tree.namespaces(&i.namespaces, self.budget())?;
                }
                _ => {
                    for (prefix, uri) in i.namespaces.iter().filter(|(prefix, _)| !is_foreign(prefix)) {
                        out.namespace(prefix.as_deref(), uri)?;
                    }
                }
            }
            self.attribute_sets(&i.sets, cx, out)?;
            for (name, value) in &i.attributes {
                let value = self.avt(value, cx, frame)?;
                out.attribute(name, &value, None, None)?;
            }
            self.exec(&i.body, cx, frame, out).map(|_| ())
        })
    }

    /// The name for `xsl:element` and `xsl:attribute`.
    #[inline(never)]
    fn computed_name(
        self: &Rc<Self>,
        name: &ComputedName,
        codes: [&'static str; 3],
        default: bool,
        cx: &Cx,
        frame: &Frame,
    ) -> Result<QName> {
        let [invalid, undeclared, namespace] = codes;
        let text = self.avt(&name.name, cx, frame)?;
        let text = trim_xml_whitespace(&text);
        let uri = self.optional_avt(&name.namespace, cx, frame)?;
        if let Some(uri) = &uri {
            if **uri == *XMLNS || !nimloth_xdm::uri::is_valid_reference(uri) {
                return Err(Error::new(namespace, format!("'{uri}' cannot be a namespace")));
            }
        }
        // There is another attribute for the namespace (§5.1.1).
        if text.starts_with("Q{") {
            return Err(Error::new(invalid, format!("'{text}' is not a name with a prefix or without one")));
        }
        if let Some(uri) = &uri {
            let (prefix, local) = match text.split_once(':') {
                Some((prefix, local)) => (Some(prefix), local),
                None => (None, text),
            };
            if !is_ncname(local) || prefix.is_some_and(|p| !is_ncname(p)) {
                return Err(Error::new(invalid, format!("'{text}' is not a name")));
            }
            if uri.is_empty() {
                return Ok(QName::local(local));
            }
            // Prefixes that mean something else are replaced later.
            let prefix = prefix.filter(|p| *p != "xmlns" && (*p == "xml") == (**uri == *namespaces::XML));
            return Ok(QName::with_prefix(prefix, Some(uri), local));
        }
        let found = expand(text, invalid, &|prefix| match prefix {
            "xml" => Some(namespaces::XML.to_owned()),
            _ => name.namespaces.get(prefix).filter(|u| !u.is_empty()).cloned(),
        });
        let found = found.map_err(|e| {
            let unbound = text.split_once(':').is_some_and(|(p, l)| is_ncname(p) && is_ncname(l));
            if unbound { Error::new(undeclared, e.message()) } else { e }
        })?;
        if found.namespace() == Some(XMLNS) {
            return Err(Error::new(namespace, format!("'{XMLNS}' cannot be a namespace")));
        }
        if found.namespace().is_none() && default {
            if let Some(uri) = name.namespaces.get("").filter(|u| !u.is_empty()) {
                return Ok(QName::new(Some(uri), found.local_name()));
            }
        }
        Ok(found)
    }

    #[inline(never)]
    fn element(self: &Rc<Self>, i: &Element, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let name = self.computed_name(&i.name, ["XTDE0820", "XTDE0830", "XTDE0835"], true, cx, frame)?;
        self.construct(&name, i.inherit, &i.validate, Bases::of(i.base.as_deref()), out, &mut |out| {
            self.attribute_sets(&i.sets, cx, out)?;
            self.exec(&i.body, cx, frame, out).map(|_| ())
        })
    }

    /// Writes the attributes of attribute sets (§10.2).
    fn attribute_sets(self: &Rc<Self>, sets: &[usize], cx: &Cx, out: &mut Out) -> Result<()> {
        // §15.6: they have no merge group, like everything else that is called.
        if !sets.is_empty() && cx.dynamic.merge_key.is_some() {
            let cx = cx.with(|d| (d.merge_group, d.merge_key) = (None, None));
            return self.sets_within(sets, &mut Vec::new(), &cx, out);
        }
        self.sets_within(sets, &mut Vec::new(), cx, out)
    }

    /// `users` are the sets that use these.
    fn sets_within(self: &Rc<Self>, sets: &[usize], users: &mut Vec<usize>, cx: &Cx, out: &mut Out) -> Result<()> {
        if sets.is_empty() {
            return Ok(());
        }
        self.check_stack()?;
        let program = Arc::clone(&self.program);
        for symbol in sets {
            let index = program.set_symbols.get(*symbol).copied().unwrap_or(usize::MAX);
            let Some(set) = program.sets.get(index) else { continue };
            if users.contains(symbol) {
                let message = format!("the attribute set '{}' uses itself", set.name.lexical());
                return Err(Error::new("XTDE0640", message));
            }
            users.push(*symbol);
            for (used, body) in &set.parts {
                self.sets_within(used, users, cx, out)?;
                if body.is_empty() {
                    // Sets that use each other can be visited very often.
                    self.budget().spend(1)?;
                }
                let mut slots = vec![Sequence::empty(); set.slots];
                self.exec(body, cx, &mut Frame::of(&mut slots), out)?;
            }
            users.pop();
        }
        Ok(())
    }

    #[inline(never)]
    fn attribute(self: &Rc<Self>, i: &Attribute, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let name = self.computed_name(&i.name, ["XTDE0850", "XTDE0860", "XTDE0865"], false, cx, frame)?;
        // With `namespace=""` as well: written down, it would be a declaration.
        if name.is(None, "xmlns") {
            return Err(Error::new("XTDE0855", "the name of an attribute cannot be xmlns"));
        }
        let separator = self.optional_avt(&i.separator, cx, frame)?;
        let value = if i.compatible && separator.is_none() && matches!(i.content, Content::Select(_)) {
            let value = self.content(&i.content, cx, frame)?;
            self.simple(&value.first().cloned().map(Sequence::one).unwrap_or_default(), " ")?
        } else {
            self.simple_content(&i.content, separator.as_deref(), cx, frame)?
        };
        let (value, ty) = self.validate_attribute(&name, &value, &i.validate)?;
        out.attribute(&name, &value, ty.as_ref(), None)
    }

    #[inline(never)]
    fn namespace(
        self: &Rc<Self>,
        name: &Avt,
        content: &Content,
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let prefix = self.avt(name, cx, frame)?;
        let prefix = trim_xml_whitespace(&prefix).to_owned();
        if !prefix.is_empty() && !is_ncname(&prefix) || prefix == "xmlns" {
            return Err(Error::new("XTDE0920", format!("'{prefix}' cannot be a namespace prefix")));
        }
        let uri = self.simple_content(content, Some(" "), cx, frame)?;
        if (prefix == "xml") != (uri == namespaces::XML) {
            return Err(Error::new("XTDE0925", "only the prefix xml can have the namespace of XML"));
        }
        if uri.is_empty() {
            return Err(Error::new("XTDE0930", "the URI of the namespace is empty"));
        }
        if uri == XMLNS {
            return Err(Error::new("XTDE0905", format!("'{uri}' cannot be a namespace")));
        }
        out.namespace(Some(prefix.as_str()).filter(|p| !p.is_empty()), &uri)
    }

    #[inline(never)]
    fn comment(self: &Rc<Self>, content: &Content, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let text = self.simple_content(content, Some(" "), cx, frame)?;
        // Hyphens are separated by spaces (§11.6).
        let mut safe = String::with_capacity(text.len());
        for c in text.chars() {
            if c == '-' && safe.ends_with('-') {
                safe.push(' ');
            }
            safe.push(c);
        }
        if safe.ends_with('-') {
            safe.push(' ');
        }
        out.comment(&safe, None)
    }

    #[inline(never)]
    fn processing_instruction(
        self: &Rc<Self>,
        (name, content, base): &(Avt, Content, Option<Arc<str>>),
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let name = self.avt(name, cx, frame)?;
        let name = trim_xml_whitespace(&name);
        if !is_ncname(name) || name.eq_ignore_ascii_case("xml") {
            return Err(Error::new("XTDE0890", format!("'{name}' cannot be the name of a processing instruction")));
        }
        let text = self.simple_content(content, Some(" "), cx, frame)?;
        let text = text.trim_start_matches(nimloth_xdm::chars::is_xml_whitespace).replace("?>", "? >");
        out.processing_instruction(name, &text, base.as_deref())
    }

    #[inline(never)]
    fn document(
        self: &Rc<Self>,
        body: &Body,
        validate: &Validate,
        (base, original): (Option<String>, Option<&Node>),
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let mut own = Out::document(base.as_deref());
        if let (Out::Tree(tree), Some(original)) = (&mut own, original) {
            tree.copy_entities(original);
        }
        if let (Out::Tree(tree), Validation::Strip) = (&mut own, &validate.how) {
            tree.strip_types();
        }
        self.exec(body, cx, frame, &mut own)?;
        for item in own.finish()?.iter() {
            let Item::Node(node) = item else { continue };
            let node = self.validate(node, validate)?;
            out.item(&Item::Node(node), self.budget())?;
        }
        Ok(())
    }

    #[inline(never)]
    fn copy(self: &Rc<Self>, i: &Copy, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let selected;
        let (item, cx) = match &i.select {
            None => match cx.item() {
                Some(item) => (item.clone(), cx),
                None => return Err(Error::new("XTTE0945", "there is no context item to be copied")),
            },
            Some(select) => {
                let value = self.eval(select, cx, frame)?;
                let item = match value.as_slice() {
                    [] => return Ok(()),
                    [item] => item.clone(),
                    _ => return Err(Error::new("XTTE3180", "more than one item is selected")),
                };
                selected = cx.without_rule().focused(item.clone(), 1, 1);
                (item, &selected)
            }
        };
        let Item::Node(node) = &item else { return out.item(&item, self.budget()) };
        match node.kind() {
            NodeKind::Document => {
                let source = (node.base_uri_within(self.budget())?, Some(node));
                self.document(&i.body, &i.validate, source, cx, frame, out)
            }
            NodeKind::Element => {
                let Some(name) = node.name() else { return Ok(()) };
                // Only an element that is on its own needs a base URI.
                let (usual, outer) = match matches!(out, Out::Tree(_)) && !validates(&i.validate) {
                    true => (None, None),
                    false => (node.base_uri_within(self.budget())?, node.outer_base_uri_within(self.budget())?),
                };
                let base = Bases { usual: usual.as_deref(), of_attribute: i.base.as_deref().or(outer.as_deref()) };
                self.construct(name, i.inherit, &i.validate, base, out, &mut |out| {
                    if let (true, Out::Tree(tree)) = (i.namespaces, &mut *out) {
                        tree.scope_of(node, self.budget())?;
                    } else if i.namespaces {
                        let namespaces = node.in_scope_namespaces();
                        self.budget().spend(namespace_steps(namespaces.len()))?;
                        for (prefix, uri) in namespaces {
                            out.namespace(prefix.as_deref(), &uri)?;
                        }
                    }
                    self.attribute_sets(&i.sets, cx, out)?;
                    self.exec(&i.body, cx, frame, out).map(|_| ())
                })
            }
            _ => self.copy_node(node, i.namespaces, i.inherit, &i.validate, i.base.as_deref(), out),
        }
    }

    /// A deep copy of a node.
    pub fn copy_node(
        self: &Rc<Self>,
        node: &Node,
        namespaces: bool,
        inherit: bool,
        validate: &Validate,
        base: Option<&str>,
        out: &mut Out,
    ) -> Result<()> {
        let is_tree = matches!(node.kind(), NodeKind::Document | NodeKind::Element);
        let validated = matches!(validate.how, Validation::Strict | Validation::Lax | Validation::Type(_));
        let mode = CopyMode { namespaces, inherit, strip: !matches!(validate.how, Validation::Preserve) };
        check_copy(node, &mode, &XSLT, self.budget())?;
        if validated && is_tree {
            let copy = copy_alone(node, &CopyMode { strip: true, ..mode }, base, self.budget())?;
            let copy = self.validate(&copy, validate)?;
            return out.item(&Item::Node(copy), self.budget());
        }
        if validated && node.kind() == NodeKind::Attribute {
            let Some(name) = node.name() else { return Ok(()) };
            let value = node.string_value();
            let (value, ty) = match &validate.how {
                Validation::Type(ty) if !ty.is_simple() => {
                    return Err(Error::new("XTTE1535", "an attribute cannot have a complex type"));
                }
                _ => self.validate_attribute(name, &value, validate)?,
            };
            return out.attribute(name, &value, ty.as_ref(), base);
        }
        match out {
            Out::Tree(tree) => tree.copy(node, &mode, self.budget()),
            _ => out.item(&Item::Node(copy_alone(node, &mode, base, self.budget())?), self.budget()),
        }
    }

    #[inline(never)]
    fn copy_of(self: &Rc<Self>, i: &CopyOf, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        self.each(&i.select, false, cx, frame, &mut |item, _, _, _| {
            self.budget().spend(1)?;
            self.copy_item(i, &item, out)?;
            if item.as_node().is_some_and(Node::is_streamed) {
                self.settle()?;
            }
            Ok(false)
        })?;
        Ok(())
    }

    fn copy_item(self: &Rc<Self>, i: &CopyOf, item: &Item, out: &mut Out) -> Result<()> {
        let Item::Node(node) = item else { return out.item(item, self.budget()) };
        let before = out.items_so_far().map_or(0, <[Item]>::len);
        self.copy_node(node, i.namespaces, true, &i.validate, i.base.as_deref(), out)?;
        if i.accumulators {
            if let Some(items) = out.items_so_far() {
                for copy in items.iter().skip(before).filter_map(Item::as_node) {
                    self.keep_accumulators(&[(node.clone(), copy.clone())]);
                }
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn for_each(self: &Rc<Self>, i: &ForEach, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        if i.sort.is_empty() && self.may_read() {
            return self.for_each_read(i, cx, frame, out);
        }
        let value = self.sorted(&i.select, &i.sort, cx, frame)?;
        let mut cx = cx.without_rule();
        let size = value.len();
        for (index, item) in value.iter().enumerate() {
            cx = cx.focused(item.clone(), index + 1, size);
            self.exec(&i.body, &cx, frame, out)?;
        }
        Ok(())
    }

    /// The items of an expression in the order of sort keys.
    #[inline(never)]
    pub(super) fn sorted(
        self: &Rc<Self>,
        select: &Xp,
        sort: &[SortKey],
        cx: &Cx,
        frame: &mut Frame,
    ) -> Result<Sequence> {
        let value = self.eval(select, cx, frame)?;
        self.sort(value, sort, cx, frame)
    }

    #[inline(never)]
    fn for_each_read(self: &Rc<Self>, i: &ForEach, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let inner = cx.without_rule();
        self.each(&i.select, self.needs_size(i.size), cx, frame, &mut |item, position, size, frame| {
            self.exec(&i.body, &inner.focused(item, position, size), frame, out).map(|_| false)
        })?;
        Ok(())
    }

    #[inline(never)]
    fn iterate(self: &Rc<Self>, i: &Iterate, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        for param in &i.params {
            let default = self.default_value(param, cx, frame)?;
            if let Some(place) = frame.get_mut(param.slot) {
                *place = default;
            }
        }
        let inner = cx.without_rule();
        let ended = self.each(&i.select, self.needs_size(i.size), cx, frame, &mut |item, position, size, frame| {
            self.iteration(i, &inner.focused(item, position, size), frame, out)
        })?;
        if let (Some(completion), false) = (&i.completion, ended) {
            let outer = Cx { focus: None, dynamic: Rc::clone(&inner.dynamic) };
            let value = self.content(completion, &outer, frame)?;
            out.sequence(&value, self.budget())?;
        }
        Ok(())
    }

    /// Executes `xsl:iterate` for an item. Returns whether that was the last one.
    #[inline(never)]
    fn iteration(self: &Rc<Self>, i: &Iterate, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<bool> {
        let given = match self.exec(&i.body, cx, frame, out)? {
            Flow::Normal => return Ok(false),
            Flow::Break | Flow::Call(_) => return Ok(true),
            Flow::Next(given) => given,
        };
        for (name, value) in given {
            let Some(param) = i.params.iter().find(|p| p.name == name) else { continue };
            let value = match &param.ty {
                Some(ty) => self.convert_param(value, ty, &param.name)?,
                None => value,
            };
            if let Some(place) = frame.get_mut(param.slot) {
                *place = value;
            }
        }
        Ok(false)
    }

    #[inline(never)]
    fn analyze_string(self: &Rc<Self>, i: &AnalyzeString, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let parts = self.matched_parts(i, cx, frame)?;
        let size = parts.len();
        let outer = cx.without_rule();
        for (index, (text, groups)) in parts.into_iter().enumerate() {
            let body = if groups.is_some() { &i.matching } else { &i.other };
            let Some(body) = body else { continue };
            let item = Item::Atomic(AtomicValue::string(text));
            let groups = groups.or_else(|| Some(Rc::new(Vec::new())));
            let cx = outer.with(|d| d.regex = groups).focused(item, index + 1, size);
            self.exec(body, &cx, frame, out)?;
        }
        Ok(())
    }

    /// The parts of the string, with the groups of those that match.
    #[inline(never)]
    fn matched_parts(self: &Rc<Self>, i: &AnalyzeString, cx: &Cx, frame: &mut Frame) -> Result<Vec<Part>> {
        let value = self.eval(&i.select, cx, frame)?;
        let input = match &*self.atomize(&value)? {
            // The same as an empty string, which the expression may match (§17.1).
            [] => String::new(),
            [one]
                if matches!(
                    one.plain(),
                    AtomicValue::String(..) | AtomicValue::UntypedAtomic(_) | AtomicValue::AnyUri(_)
                ) =>
            {
                one.string_value()
            }
            _ => return Err(Error::new("XPTY0004", "xsl:analyze-string needs a single string")),
        };
        let regex = self.avt(&i.regex, cx, frame)?;
        let flags = self.optional_avt(&i.flags, cx, frame)?.unwrap_or_default();
        let found = nimloth_functions::find_matches(&input, &regex, &flags, self.budget());
        let (matches, rest) = found.map_err(|e| {
            let code = match e.code().local_name() {
                "FORX0001" => "XTDE1145",
                "FORX0002" => "XTDE1140",
                _ => return e,
            };
            Error::new(code, e.message())
        })?;
        let mut parts: Vec<Part> = Vec::new();
        for found in matches {
            if !found.before.is_empty() {
                parts.push((found.before, None));
            }
            let text = found.groups.first().cloned().unwrap_or_default();
            parts.push((text, Some(Rc::new(found.groups))));
        }
        if !rest.is_empty() {
            parts.push((rest, None));
        }
        Ok(parts)
    }

    #[inline(never)]
    fn message(self: &Rc<Self>, i: &Message, default: &str, assertion: bool, cx: &Cx, frame: &mut Frame) -> Result<()> {
        self.bind_branch();
        // Errors do not end what reads for others.
        let frame = &mut frame.joined(Joining::alone());
        let cx = cx.temporary();
        let mut own = Out::document(i.base.as_deref());
        for content in &i.content {
            // Errors in the message do not end the transformation (§23.1).
            let written = match content {
                Content::Select(xp) => self.eval(xp, &cx, frame).and_then(|v| own.sequence(&v, self.budget())),
                Content::Body(body) => self.exec(body, &cx, frame, &mut own).map(|_| ()),
            };
            match written {
                Err(e) if is_fatal(&e) => return Err(e),
                Err(e) => {
                    let text = format!("[{}: {}]", e.code().lexical(), e.message());
                    own = Out::document(i.base.as_deref());
                    own.text(&text, None)?;
                    break;
                }
                Ok(()) => {}
            }
        }
        let content = own.finish()?.first().and_then(Item::as_node).cloned();
        let Some(content) = content else { return Ok(()) };
        let terminate = match self.optional_avt(&i.terminate, &cx, frame)? {
            None => assertion,
            Some(value) => crate::syntax::boolean(&value)
                .ok_or_else(|| Error::new("XTDE0030", format!("'{value}' is not permitted for terminate")))?,
        };
        let mut code = None;
        if let Some(name) = self.optional_avt(&i.code, &cx, frame)? {
            // An invalid name is ignored (§23.1).
            code = expand(&name, "XTDE0290", &|prefix| i.namespaces.get(prefix).cloned()).ok();
        }
        let code = code.unwrap_or_else(|| QName::with_prefix(Some("err"), Some(namespaces::ERR), default));
        let text = content.string_value();
        self.messages.borrow_mut().push(MessageRecord {
            content: content.clone(),
            code: Some(code.clone()),
            terminate,
        });
        if terminate {
            let text = if text.is_empty() { "the stylesheet ended the transformation".to_owned() } else { text };
            let value = Sequence::one(Item::Node(content));
            return Err(Error::custom(code, text).with_value(value));
        }
        Ok(())
    }

    #[inline(never)]
    fn try_catch(
        self: &Rc<Self>,
        i: &Try,
        place: Option<&Arc<Origin>>,
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<Flow> {
        // Errors do not end what reads for others.
        let frame = &mut frame.joined(Joining::alone());
        let results = self.results.borrow().len();
        let mut own = Out::items();
        self.attempts.set(self.attempts.get() + 1);
        let attempt = match &i.content {
            Content::Select(xp) => {
                self.eval(xp, cx, frame).and_then(|v| own.sequence(&v, self.budget())).map(|()| Flow::Normal)
            }
            Content::Body(body) => self.exec(body, cx, frame, &mut own),
        };
        self.attempts.set(self.attempts.get().saturating_sub(1));
        let error = match attempt {
            Ok(flow) => {
                out.sequence(&own.finish()?, self.budget())?;
                return Ok(flow);
            }
            Err(error) if is_fatal(&error) => return Err(error),
            Err(error) => error,
        };
        // An error in a document that is being read belongs to the instruction
        // that reads it, and only an xsl:try around that can catch it (§2.12, §18.1).
        for stream in self.streams.borrow().iter() {
            stream.check()?;
        }
        let wrote = !matches!(&own, Out::Items(items) if items.is_empty());
        drop(own);
        let catch = self.caught(i, place, error, (results, wrote), cx, frame)?;
        match &catch.content {
            Content::Select(xp) => {
                let value = self.eval(xp, cx, frame)?;
                out.sequence(&value, self.budget())?;
                Ok(Flow::Normal)
            }
            Content::Body(body) => self.exec(body, cx, frame, out),
        }
    }

    /// The `xsl:catch` for an error, whose variables get their values.
    /// `results` is the number of results before, and `wrote` whether there
    /// was output.
    #[inline(never)]
    fn caught<'b>(
        &self,
        i: &'b Try,
        place: Option<&Arc<Origin>>,
        error: Error,
        (results, wrote): (usize, bool),
        cx: &Cx,
        frame: &mut Frame,
    ) -> Result<&'b Catch> {
        // Errors in global variables belong to the stylesheet as a whole.
        if error.is_global() {
            return Err(error);
        }
        let Some(catch) = i.catches.iter().find(|c| catches(c, error.code())) else { return Err(error) };
        if !i.rollback && wrote && !cx.dynamic.temporary {
            let message = format!("what was written before the error cannot be undone ({})", error.message());
            return Err(Error::new("XTDE3530", message));
        }
        // Results that are complete stay, the others are undone.
        let mut number = 0;
        self.results.borrow_mut().retain(|r| {
            number += 1;
            number <= results || r.complete
        });
        *self.result_uris.borrow_mut() = self.results.borrow().iter().map(|r| r.uri().map(str::to_owned)).collect();
        let atom = |value: AtomicValue| Sequence::one(Item::Atomic(value));
        let origin = error.origin().or(place.map(|p| &**p));
        let module = origin.and_then(|o| o.module.as_deref());
        let module = module.map(|m| atom(AtomicValue::string(m))).unwrap_or_default();
        let line = origin.and_then(|o| o.line).map(|l| atom(AtomicValue::integer(i64::from(l))));
        let values = [
            atom(AtomicValue::QName(error.code().clone())),
            atom(AtomicValue::string(error.message())),
            error.value().cloned().unwrap_or_default(),
            module,
            line.unwrap_or_default(),
            // Expressions do not know their column in the module.
            Sequence::empty(),
        ];
        for (slot, value) in catch.slots.iter().zip(values) {
            if let Some(place) = frame.get_mut(*slot) {
                *place = value;
            }
        }
        Ok(catch)
    }

    #[inline(never)]
    fn map(self: &Rc<Self>, body: &Body, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        if matches!(out, Out::Parts(flow) if flow.takes_parts()) {
            return self.map_in_parts(body, cx, frame, out);
        }
        let value = if self.may_read() {
            let mut own = Out::items();
            self.fork(body, cx, frame, &mut own)?;
            own.finish()?
        } else {
            self.body(body, cx, frame)?
        };
        let mut map = XdmMap::new();
        for item in value.iter() {
            let Item::Map(entries) = item else {
                return Err(not_a_map(item));
            };
            for (key, value) in entries.entries() {
                self.budget().spend(1)?;
                if !map.insert_new(key.clone(), value.clone()) {
                    self.budget().spend(digits_cost(key))?;
                    return Err(duplicate_key(key));
                }
            }
        }
        out.item(&Item::Map(map), self.budget())
    }

    /// Writes a map to a result, with one entry after the other.
    #[inline(never)]
    fn map_in_parts(self: &Rc<Self>, body: &Body, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        if let Out::Parts(flow) = out {
            flow.start_map()?;
        }
        self.fork(body, cx, frame, out)?;
        if let Out::Parts(flow) = out {
            flow.end()?;
        }
        Ok(())
    }

    /// Writes an entry to the map that is open in a result.
    #[inline(never)]
    fn entry_in_parts(
        self: &Rc<Self>,
        key: &AtomicValue,
        content: &Content,
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        if let Out::Parts(flow) = out {
            flow.start_entry(key)?;
        }
        match content {
            Content::Select(xp) => self.write_each(xp, cx, frame, out)?,
            Content::Body(body) => {
                self.exec(body, cx, frame, out)?;
            }
        }
        if let Out::Parts(flow) = out {
            flow.end()?;
        }
        Ok(())
    }

    #[inline(never)]
    fn map_entry(
        self: &Rc<Self>,
        key: &Xp,
        content: &Content,
        cx: &Cx,
        frame: &mut Frame,
        out: &mut Out,
    ) -> Result<()> {
        let key = self.eval(key, cx, frame)?;
        let mut keys = self.atomize(&key)?;
        let (Some(key), true) = (keys.pop(), keys.is_empty()) else {
            return Err(Error::new("XPTY0004", "a key must be a single value"));
        };
        if matches!(out, Out::Parts(flow) if flow.in_map()) {
            return self.entry_in_parts(&key, content, cx, frame, out);
        }
        let value = self.content(content, cx, frame)?;
        let mut map = XdmMap::new();
        map.insert(key, value);
        out.item(&Item::Map(map), self.budget())
    }

    /// A sequence constructor with `xsl:on-empty` or `xsl:on-non-empty`
    /// (§8.4).
    #[inline(never)]
    fn conditional(self: &Rc<Self>, parts: &[Conditional], cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<Flow> {
        let mut values = Vec::with_capacity(parts.len());
        let mut flow = Flow::Normal;
        for part in parts {
            values.push(match part {
                // Nothing is executed after xsl:break or xsl:next-iteration, but what was before is written.
                Conditional::Always(instruction) if matches!(flow, Flow::Normal) => {
                    let mut own = Out::items();
                    flow = self.exec(instruction, cx, frame, &mut own)?;
                    own.finish()?
                }
                _ => Sequence::empty(),
            });
        }
        let empty = values.iter().all(|v| v.iter().all(is_vacuous));
        // What xsl:on-empty yields takes the place of all else.
        let replaced = empty && parts.iter().any(|p| matches!(p, Conditional::OnEmpty(_)));
        for (part, value) in parts.iter().zip(values) {
            match part {
                Conditional::Always(_) if replaced => {}
                Conditional::Always(_) => {
                    // Constructed nodes are only there for this purpose.
                    out.sequence(&value, self.budget())?;
                }
                Conditional::OnEmpty(content) if empty => {
                    let value = self.content(content, cx, frame)?;
                    out.sequence(&value, self.budget())?;
                }
                Conditional::OnNonEmpty(content) if !empty => {
                    let value = self.content(content, cx, frame)?;
                    out.sequence(&value, self.budget())?;
                }
                _ => {}
            }
        }
        Ok(flow)
    }

    #[inline(never)]
    fn source_document(self: &Rc<Self>, i: &SourceDocument, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        let href = self.avt(&i.href, cx, frame)?;
        if i.streamable {
            let (uri, fragment) = absolute(&href, i.base.as_deref())?;
            let options = self.xpath.resources.parse_options();
            let stream = match fragment.filter(|f| !f.is_empty()) {
                Some(_) => None,
                None => self.open_stream(&uri, i.package, &i.accumulators, Some(&i.validate), options)?,
            };
            if let Some(stream) = stream {
                return self.with_stream(&stream, |root| {
                    let cx = cx.without_rule().focused(Item::Node(root), 1, 1);
                    self.exec(&i.body, &cx, frame, out).map(|_| ())
                });
            }
        }
        let node = self.read_document(&href, i.base.as_deref(), i.package, &i.validate, &i.accumulators)?;
        let cx = cx.without_rule().focused(Item::Node(node), 1, 1);
        self.exec(&i.body, &cx, frame, out).map(|_| ())
    }

    /// Reads a document as `fn:doc` does, with validation. Only the given accumulators apply to it.
    pub fn read_document(
        self: &Rc<Self>,
        href: &str,
        base: Option<&str>,
        package: usize,
        validate: &Validate,
        accumulators: &[usize],
    ) -> Result<Node> {
        let (uri, fragment) = absolute(href, base)?;
        let resources = &self.xpath.resources;
        self.reads_text(&uri, false)?;
        let mut node = crate::loader::doc(resources, &uri, self.budget())?;
        self.reads_text(&uri, true)?;
        if self.lacks_accumulators(accumulators) && resources.document(&uri).is_some() {
            // `fn:doc` returns the same document of the host, and has all of them.
            self.budget().spend(node.document().node_count() as u64)?;
            node = node.duplicate();
        }
        let node = match validate.how {
            Validation::Strict | Validation::Lax | Validation::Type(_) => self.validate(&node, validate)?,
            _ => node,
        };
        let node = self.strip(node, package)?;
        self.restrict_accumulators(&node, accumulators);
        Ok(match fragment {
            Some(pointer) if !pointer.is_empty() => crate::loader::fragment(&node, &pointer, self.budget())?
                .ok_or_else(|| Error::new("XTDE1160", format!("there is no element '{pointer}'")))?,
            _ => node,
        })
    }
}

/// The absolute URI for a reference to a document, and its fragment.
pub(crate) fn not_a_map(item: &Item) -> Error {
    Error::new("XTTE3375", format!("xsl:map contains {}", item.describe()))
}

pub(crate) fn duplicate_key(key: &AtomicValue) -> Error {
    Error::new("XTDE3365", format!("the key {} occurs twice", key.string_value()))
}

pub(super) fn absolute(href: &str, base: Option<&str>) -> Result<(String, Option<String>)> {
    // Characters that need to be escaped are (§5.8).
    let href = &*trim_xml_whitespace(href).replace(' ', "%20");
    if !nimloth_xdm::uri::is_valid_reference(href) {
        return Err(Error::new("FODC0005", format!("'{href}' is not a valid URI reference")));
    }
    let absolute = match base {
        Some(base) if !nimloth_xdm::uri::is_absolute(href) => nimloth_xdm::uri::resolve(base, href)
            .ok_or_else(|| Error::new("FODC0002", format!("'{href}' cannot be resolved")))?,
        _ => href.to_owned(),
    };
    Ok(match absolute.split_once('#') {
        Some((uri, fragment)) => (uri.to_owned(), Some(fragment.to_owned())),
        None => (absolute, None),
    })
}

/// Whether an element has to be complete before it becomes a part of a tree.
fn validates(validate: &Validate) -> bool {
    !matches!(validate.how, Validation::Preserve | Validation::Strip)
}

/// The string for a node with simple content while it is put together.
#[derive(Default)]
pub(super) struct Simple {
    out: String,
    started: bool,
    /// Adjacent text nodes are one.
    after_text: bool,
}

impl Simple {
    fn separate(&mut self, separator: &str) {
        if self.started {
            self.out.push_str(separator);
        }
    }

    pub fn finish(self) -> String {
        self.out
    }
}

fn catches(catch: &Catch, code: &QName) -> bool {
    catch.errors.is_empty()
        || catch.errors.iter().any(|test| match test {
            ErrorTest::Any => true,
            ErrorTest::Name(name) => name == code,
            ErrorTest::Namespace(uri) => uri.as_deref() == code.namespace(),
            ErrorTest::Local(local) => **local == *code.local_name(),
        })
}

/// The members of an array, also of those within it.
fn flattened(item: &Item) -> Vec<Item> {
    let mut out = Vec::new();
    let mut open = vec![item.clone()];
    while let Some(item) = open.pop() {
        match &item {
            Item::Array(array) => open.extend(array.members().iter().flat_map(|m| m.iter().cloned())),
            _ => out.push(item),
        }
    }
    out
}

/// Whether the text of a value is empty. That of a long number is not made for this.
fn is_empty_text(value: &AtomicValue) -> bool {
    digits_cost(value) == 0 && value.string_value().is_empty()
}

/// Whether an item adds nothing to the content of a node (§8.4.2).
fn is_vacuous(item: &Item) -> bool {
    match item {
        Item::Atomic(value) => is_empty_text(value),
        Item::Node(node) => match node.kind() {
            NodeKind::Text => node.string_value().is_empty(),
            NodeKind::Document => !node.has_children(),
            _ => false,
        },
        Item::Array(_) => flattened(item).iter().all(is_vacuous),
        _ => false,
    }
}

/// Whether `xsl:where-populated` keeps an item (§8.4.1).
fn is_populated(item: &Item) -> bool {
    match item {
        Item::Atomic(value) => !is_empty_text(value),
        Item::Node(node) => match node.kind() {
            NodeKind::Document | NodeKind::Element => node.has_children(),
            _ => node.axis(Axis::SelfAxis).any(|n| !n.string_value().is_empty()),
        },
        Item::Map(map) => !map.is_empty(),
        Item::Array(_) => flattened(item).iter().any(is_populated),
        Item::Function(_) => true,
    }
}
