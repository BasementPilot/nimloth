//! Evaluation of node constructors (XQuery 3.1 §3.9).

use std::sync::Arc;

use nimloth_xdm::chars::{is_ncname, is_xml_whitespace, trim_xml_whitespace};
use nimloth_xdm::node::construct::{CopyMode, Tree, XQUERY, check_copy};
use nimloth_xdm::{AtomicValue, DocumentBuilder, Error, Item, LoneNode, Node, QName, Result, Sequence, namespaces};

use super::{Evaluator, Focus};
use crate::compile::ir::{Ir, IrKind};
use crate::compile::query::{ElementIr, MANY_NAMESPACES, NameIr, PartIr, QueryIr};

type Value = Result<Sequence>;

/// Which names a constructor takes.
#[derive(Clone, Copy, PartialEq)]
enum NameOf {
    Element,
    Attribute,
}

/// Whether [`Evaluator::write_in_place`] knows the parts of an expression.
fn has_parts(ir: &Ir) -> bool {
    match &ir.kind {
        IrKind::Sequence(_)
        | IrKind::If { .. }
        | IrKind::Let { .. }
        | IrKind::For { .. }
        | IrKind::SimpleMap { .. } => true,
        IrKind::Query(query) => matches!(
            **query,
            QueryIr::Element(_) | QueryIr::Flwor { .. } | QueryIr::Switch { .. } | QueryIr::Typeswitch { .. }
        ),
        _ => false,
    }
}

/// Whether constructors of elements are among the expressions that have the items of a value.
/// Of long rows of conditions, only the first ones are looked at.
fn makes_elements(ir: &Ir) -> bool {
    const MOST: usize = 32;
    let mut open = vec![ir];
    for _ in 0..MOST {
        let Some(ir) = open.pop() else { return false };
        match &ir.kind {
            IrKind::Sequence(parts) => open.extend(parts.iter().take(MOST)),
            IrKind::For { body, .. } | IrKind::Let { body, .. } => open.push(body),
            IrKind::If { then_branch, else_branch, .. } => open.extend([&**else_branch, &**then_branch]),
            IrKind::SimpleMap { rhs, .. } => open.push(rhs),
            IrKind::Query(query) => match &**query {
                QueryIr::Element(_) => return true,
                QueryIr::Flwor { body, .. } => open.push(body),
                QueryIr::Switch { cases, default, .. } => {
                    open.push(default);
                    open.extend(cases.iter().take(MOST).map(|(_, body)| body));
                }
                QueryIr::Typeswitch { cases, .. } => open.extend(cases.iter().take(MOST).map(|case| &case.body)),
                _ => {}
            },
            _ => {}
        }
    }
    false
}

#[inline(never)]
fn finished(tree: Box<Tree>) -> Value {
    Ok(Sequence::one(Item::Node(tree.finish()?)))
}

impl Evaluator<'_> {
    /// Evaluates a node constructor.
    #[inline(never)]
    pub(super) fn construct(&mut self, query: &QueryIr, focus: Option<&Focus>) -> Value {
        match query {
            QueryIr::Element(element) => {
                let mut tree = self.tree(false);
                self.write_element(element, focus, false, &mut tree)?;
                finished(tree)
            }
            QueryIr::Document(value) => {
                let mut tree = self.tree(true);
                if !self.stat.settings.preserve_types {
                    tree.strip_types();
                }
                self.write_value(value, focus, false, &mut tree)?;
                finished(tree)
            }
            _ => self.lone_node(query, focus),
        }
    }

    /// A tree in construction. It is too large for the stack, where every
    /// level of nested constructors has one.
    #[inline(never)]
    fn tree(&self, document: bool) -> Box<Tree> {
        Box::new(Tree::new(self.stat.base_uri.as_deref(), document, &XQUERY))
    }

    /// The constructors of nodes that have no children.
    #[inline(never)]
    fn lone_node(&mut self, query: &QueryIr, focus: Option<&Focus>) -> Value {
        let node = match query {
            QueryIr::Attribute { name, value } => {
                let name = self.node_name(name, NameOf::Attribute, focus)?;
                let value = normal_value(&name, self.joined(value, focus)?)?;
                DocumentBuilder::lone(LoneNode::Attribute(&with_prefix(name), &value), None)?
            }
            QueryIr::Text(value) => {
                let value = self.eval(value, focus)?;
                let atoms = self.atomize(&value)?;
                if atoms.is_empty() {
                    return Ok(Sequence::empty());
                }
                DocumentBuilder::lone(LoneNode::Text(&self.join(&atoms)?), None)?
            }
            QueryIr::Comment(value) => {
                let text = self.comment_text(value, focus)?;
                DocumentBuilder::lone(LoneNode::Comment(&text), None)?
            }
            QueryIr::ProcessingInstruction { name, value } => {
                let (target, data) = self.instruction(name, value, focus)?;
                DocumentBuilder::lone(LoneNode::ProcessingInstruction(&target, &data), None)?
            }
            QueryIr::Namespace { prefix, uri } => {
                let prefix = self.prefix(prefix, focus)?;
                let uri = self.joined(uri, focus)?;
                check_namespace(prefix.as_deref(), &uri)?;
                DocumentBuilder::lone(LoneNode::Namespace(prefix.as_deref(), &uri), None)?
            }
            _ => return Err(Error::new("XPST0003", "internal error: unexpected expression kind")),
        };
        Ok(Sequence::one(Item::Node(node)))
    }

    /// The atomized value of an expression as strings with spaces between
    /// them.
    #[inline(never)]
    fn joined(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<String> {
        let value = self.eval(ir, focus)?;
        let atoms = self.atomize(&value)?;
        self.join(&atoms)
    }

    #[inline(never)]
    fn join(&self, atoms: &[AtomicValue]) -> Result<String> {
        let mut text = String::new();
        for (i, atom) in atoms.iter().enumerate() {
            if i > 0 {
                text.push(' ');
            }
            let value = atom.string_value();
            self.env.budget.spend_text(value.len() + 1)?;
            text.push_str(&value);
            self.env.limits.check_string_length(text.len())?;
        }
        Ok(text)
    }

    /// The value of an attribute or string constructor.
    #[inline(never)]
    pub(super) fn text_of_parts(&mut self, parts: &[PartIr], focus: Option<&Focus>) -> Result<String> {
        let mut text = String::new();
        for part in parts {
            match part {
                PartIr::Text(part) => {
                    self.env.budget.spend_text(part.len())?;
                    text.push_str(part);
                }
                PartIr::Enclosed(ir) | PartIr::Node(ir) => text.push_str(&self.joined(ir, focus)?),
            }
            self.env.limits.check_string_length(text.len())?;
        }
        Ok(text)
    }

    /// Writes an element with its content.
    #[inline(never)]
    fn write_element(
        &mut self,
        element: &ElementIr,
        focus: Option<&Focus>,
        nested: bool,
        tree: &mut Tree,
    ) -> Result<()> {
        let settings = self.stat.settings;
        let name = self.node_name(&element.name, NameOf::Element, focus)?;
        tree.start(&name, settings.inherit_namespaces, settings.preserve_types)?;
        if nested {
            tree.nested();
        } else {
            tree.apart();
        }
        for (prefix, uri) in &element.namespaces {
            tree.namespace(prefix.as_deref(), uri)?;
        }
        if element.offered.len() > MANY_NAMESPACES {
            self.spend(element.offered.len())?;
        }
        tree.offer(&element.offered);
        match &element.stat {
            None => self.write_parts(element, focus, tree)?,
            Some(stat) => {
                let outer = std::mem::replace(&mut self.stat, Arc::clone(stat));
                let result = self.write_parts(element, focus, tree);
                self.stat = outer;
                result?;
            }
        }
        tree.end()
    }

    fn write_parts(&mut self, element: &ElementIr, focus: Option<&Focus>, tree: &mut Tree) -> Result<()> {
        for (name, parts) in &element.attributes {
            let value = normal_value(name, self.text_of_parts(parts, focus)?)?;
            tree.attribute(name, &value, None, (false, false))?;
        }
        for part in &element.content {
            match part {
                PartIr::Text(text) => {
                    self.env.budget.spend_text(text.len())?;
                    tree.text(text)?;
                }
                PartIr::Enclosed(ir) => self.write_value(ir, focus, false, tree)?,
                PartIr::Node(ir) => self.write_value(ir, focus, true, tree)?,
            }
        }
        Ok(())
    }

    /// Writes the value of an expression as content (§3.9.1.3).
    /// `nested` is for constructors directly in that of an element.
    #[inline(never)]
    fn write_value(&mut self, ir: &Ir, focus: Option<&Focus>, nested: bool, tree: &mut Tree) -> Result<()> {
        tree.separate();
        // A new element that would be copied as it is can be made in place. One of a nested constructor is no copy (1.d).
        let in_place = (nested || self.stat.settings.preserve_namespaces) && makes_elements(ir);
        self.write_items(ir, focus, (nested, in_place), tree)?;
        tree.separate();
        Ok(())
    }

    /// Writes the items of a value. `in_place` says that there are constructors of elements among
    /// the expressions that have the items.
    fn write_items(
        &mut self,
        ir: &Ir,
        focus: Option<&Focus>,
        (nested, in_place): (bool, bool),
        tree: &mut Tree,
    ) -> Result<()> {
        if !in_place || !has_parts(ir) {
            return self.write_copies(ir, focus, tree);
        }
        self.enter(ir)?;
        let result = self.env.budget.spend(1).and_then(|()| self.write_in_place(ir, focus, nested, tree));
        self.depth -= 1;
        result.map_err(|e| e.with_span(ir.span))
    }

    /// Writes what the parts of an expression have, one after the other, so that the value is
    /// never there as a whole.
    #[inline(never)]
    fn write_in_place(&mut self, ir: &Ir, focus: Option<&Focus>, nested: bool, tree: &mut Tree) -> Result<()> {
        let how = (false, true);
        match &ir.kind {
            IrKind::Query(query) => match &**query {
                QueryIr::Element(element) => self.write_element(element, focus, nested, tree),
                QueryIr::Flwor { clauses, body } => {
                    self.each_tuple(clauses, focus, &mut |ev| ev.write_items(body, focus, how, tree))
                }
                query => match self.chosen(query, focus)? {
                    Some(body) => self.write_items(body, focus, how, tree),
                    None => Ok(()),
                },
            },
            IrKind::Sequence(parts) => parts.iter().try_for_each(|part| self.write_items(part, focus, how, tree)),
            IrKind::If { condition, then_branch, else_branch } => {
                let branch = if self.ebv(condition, focus)? { then_branch } else { else_branch };
                self.write_items(branch, focus, how, tree)
            }
            IrKind::Let { slot, value, body } => {
                let value = self.eval(value, focus)?;
                self.set_local(*slot, value);
                self.write_items(body, focus, how, tree)
            }
            IrKind::For { slot, input, body, lookup } => {
                let mut write = |ev: &mut Self, item, _| {
                    ev.set_local(*slot, Sequence::one(item));
                    ev.write_items(body, focus, how, tree).map(|()| false)
                };
                self.visit_input(lookup.as_deref(), input, focus, &mut write).map(|_| ())
            }
            IrKind::SimpleMap { lhs, rhs } => {
                let mut write = |ev: &mut Self, f: Focus| ev.write_items(rhs, Some(&f), how, tree).map(|()| false);
                self.visit_focused(lhs, focus, self.needs_size(rhs), &mut write).map(|_| ())
            }
            _ => self.write_copies(ir, focus, tree),
        }
    }

    /// Writes copies of the items of a value.
    #[inline(never)]
    fn write_copies(&mut self, ir: &Ir, focus: Option<&Focus>, tree: &mut Tree) -> Result<()> {
        let settings = self.stat.settings;
        let value = self.eval(ir, focus)?;
        self.spend(value.len())?;
        let mode =
            CopyMode { namespaces: settings.preserve_namespaces, inherit: true, strip: !settings.preserve_types };
        tree.copy_with(mode);
        for item in value.iter() {
            if let Item::Node(node) = item {
                check_copy(node, &mode, &XQUERY, self.env.budget).map_err(|e| e.with_span(ir.span))?;
            }
            tree.item(item, self.env.budget).map_err(|e| e.with_span(ir.span))?;
        }
        Ok(())
    }

    /// One atomic value for a name.
    fn name_value(&mut self, ir: &Ir, focus: Option<&Focus>, what: &str) -> Result<AtomicValue> {
        let value = self.eval(ir, focus)?;
        self.single_atomic(value, what)?
            .map(AtomicValue::into_plain)
            .ok_or_else(|| Error::new("XPTY0004", format!("{what} is empty")))
    }

    /// The name of an element or attribute (§3.9.3.1, §3.9.3.2).
    fn node_name(&mut self, name: &NameIr, of: NameOf, focus: Option<&Focus>) -> Result<QName> {
        let name = match name {
            NameIr::Fixed(name) => (**name).clone(),
            NameIr::Computed(ir) => match self.name_value(ir, focus, "the name of a node")? {
                AtomicValue::QName(name) => name,
                AtomicValue::String(text, _) | AtomicValue::UntypedAtomic(text) => self.parse_name(&text, of)?,
                other => {
                    let message = format!("a name must not be an xs:{}", other.atomic_type().local_name());
                    return Err(Error::new("XPTY0004", message));
                }
            },
        };
        let code = if of == NameOf::Element { "XQDY0096" } else { "XQDY0044" };
        let xmlns = name.prefix() == Some("xmlns")
            || name.namespace() == Some(namespaces::XMLNS)
            || (of == NameOf::Attribute && name.is(None, "xmlns"));
        let mismatch = name.prefix().is_some() && (name.prefix() == Some("xml")) != is_xml(&name);
        if xmlns || mismatch {
            return Err(Error::new(code, format!("a node cannot have the name '{}'", name.lexical())));
        }
        Ok(name)
    }

    /// A name in a string: a lexical QName or `Q{uri}local`.
    fn parse_name(&self, text: &str, of: NameOf) -> Result<QName> {
        let invalid = || Error::new("XQDY0074", format!("'{text}' is not the name of a node"));
        let name = trim_xml_whitespace(text);
        if let Some((uri, local)) = name.strip_prefix("Q{").and_then(|rest| rest.split_once('}')) {
            if !is_ncname(local) || uri.contains('{') {
                return Err(invalid());
            }
            let uri = nimloth_xdm::chars::collapse_whitespace(uri);
            return Ok(QName::new(Some(uri.as_str()).filter(|u| !u.is_empty()), local));
        }
        let (prefix, local) = match name.split_once(':') {
            Some((prefix, local)) => (Some(prefix), local),
            None => (None, name),
        };
        if !is_ncname(local) || !prefix.is_none_or(is_ncname) {
            return Err(invalid());
        }
        let uri = match prefix {
            None if of == NameOf::Attribute => None,
            _ => self.namespace(prefix),
        };
        if prefix.is_some() && uri.is_none() {
            return Err(invalid());
        }
        Ok(QName::with_prefix(prefix, uri.as_deref(), local))
    }

    #[inline(never)]
    fn comment_text(&mut self, value: &Ir, focus: Option<&Focus>) -> Result<String> {
        let text = self.joined(value, focus)?;
        if text.contains("--") || text.ends_with('-') {
            return Err(Error::new("XQDY0072", "a comment must not contain '--' or end with '-'"));
        }
        Ok(text)
    }

    /// The target and data of a processing instruction (§3.9.3.5).
    fn instruction(&mut self, name: &NameIr, value: &Ir, focus: Option<&Focus>) -> Result<(String, String)> {
        let target = match name {
            NameIr::Fixed(name) => name.local_name().to_owned(),
            NameIr::Computed(ir) => match self.name_value(ir, focus, "the name of a processing instruction")? {
                AtomicValue::String(text, _) | AtomicValue::UntypedAtomic(text) => {
                    let target = trim_xml_whitespace(&text);
                    if !is_ncname(target) {
                        let message = format!("'{text}' is not the name of a processing instruction");
                        return Err(Error::new("XQDY0041", message));
                    }
                    target.to_owned()
                }
                other => {
                    let message = format!("a name must not be an xs:{}", other.atomic_type().local_name());
                    return Err(Error::new("XPTY0004", message));
                }
            },
        };
        if target.eq_ignore_ascii_case("xml") {
            return Err(Error::new("XQDY0064", "a processing instruction cannot have the name 'xml'"));
        }
        let data = self.joined(value, focus)?;
        if data.contains("?>") {
            return Err(Error::new("XQDY0026", "a processing instruction must not contain '?>'"));
        }
        Ok((target, data.trim_start_matches(is_xml_whitespace).to_owned()))
    }

    /// The prefix of a namespace node (§3.9.3.7).
    #[inline(never)]
    fn prefix(&mut self, prefix: &NameIr, focus: Option<&Focus>) -> Result<Option<String>> {
        let ir = match prefix {
            NameIr::Fixed(name) => return Ok(Some(name.local_name().to_owned())),
            NameIr::Computed(ir) => ir,
        };
        let value = self.eval(ir, focus)?;
        match self.single_atomic(value, "the prefix of a namespace")?.map(AtomicValue::into_plain) {
            None => Ok(None),
            Some(AtomicValue::String(text, _) | AtomicValue::UntypedAtomic(text)) => {
                let prefix = trim_xml_whitespace(&text);
                if prefix.is_empty() {
                    return Ok(None);
                }
                if !is_ncname(prefix) {
                    return Err(Error::new("XQDY0074", format!("'{text}' is not a namespace prefix")));
                }
                Ok(Some(prefix.to_owned()))
            }
            Some(other) => {
                let message = format!("a prefix must not be an xs:{}", other.atomic_type().local_name());
                Err(Error::new("XPTY0004", message))
            }
        }
    }

    /// `validate` (§3.21).
    pub(super) fn validate(
        &mut self,
        how: &crate::ast::query::ValidationMode,
        expr: &Ir,
        focus: Option<&Focus>,
    ) -> Value {
        use nimloth_xdm::NodeKind;
        let value = self.eval(expr, focus)?;
        let node: Option<&Node> = match value.as_slice() {
            [Item::Node(node)] if matches!(node.kind(), NodeKind::Document | NodeKind::Element) => Some(node),
            _ => None,
        };
        let node = node.ok_or_else(|| Error::new("XQTY0030", "only one document or element can be validated"))?;
        match self.env.host {
            Some(host) => Ok(Sequence::from(host.validate(node, how, self.stat.schema.as_ref())?)),
            None => Err(Error::new("XQST0075", "there is no validation")),
        }
    }
}

fn is_xml(name: &QName) -> bool {
    name.namespace() == Some(namespaces::XML)
}

/// An attribute in a namespace always has a prefix.
fn with_prefix(name: QName) -> QName {
    match (name.prefix(), name.namespace()) {
        (None, Some(uri)) => {
            let prefix = if uri == namespaces::XML { "xml" } else { "ns0" };
            QName::with_prefix(Some(prefix), Some(uri), name.local_name())
        }
        _ => name,
    }
}

/// The value of an attribute that XML defines (§3.9.1.1).
fn normal_value(name: &QName, value: String) -> Result<String> {
    if name.is(Some(namespaces::XML), "id") {
        let value = nimloth_xdm::chars::collapse_whitespace(&value);
        if !is_ncname(&value) {
            return Err(Error::new("XQDY0091", format!("'{value}' is not a valid xml:id")));
        }
        return Ok(value);
    }
    if name.is(Some(namespaces::XML), "space") && !matches!(value.as_str(), "default" | "preserve") {
        return Err(Error::new("XQDY0092", format!("xml:space cannot be '{value}'")));
    }
    Ok(value)
}

/// Checks the namespace of a namespace constructor.
fn check_namespace(prefix: Option<&str>, uri: &str) -> Result<()> {
    let fits = match prefix {
        Some("xmlns") => false,
        Some("xml") => uri == namespaces::XML,
        _ => uri != namespaces::XML && uri != namespaces::XMLNS && !uri.is_empty(),
    };
    if fits {
        return Ok(());
    }
    let prefix = prefix.map(|p| format!("the prefix '{p}'")).unwrap_or_else(|| "the default namespace".to_owned());
    Err(Error::new("XQDY0101", format!("{prefix} cannot have the namespace '{uri}'")))
}
