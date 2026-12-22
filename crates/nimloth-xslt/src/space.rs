//! Removing whitespace and types from source documents (§4.4).

use std::collections::HashMap;
use std::sync::Arc;

use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{
    DocumentBuilder, Node, NodeEvent, NodeHandle, NodeKind, NodeSource, QName, Result, Resume, SchemaType, Typing,
    UnparsedEntity, WorkBudget, namespaces,
};

use crate::ir::{Program, SpaceRule};

/// Whether whitespace in an element is removed. Without a matching rule it
/// is kept.
fn strips(element: &Node, rules: &[SpaceRule]) -> bool {
    element.name().is_some_and(|name| strips_in(name, rules))
}

fn strips_in(name: &QName, rules: &[SpaceRule]) -> bool {
    let matching = rules.iter().filter(|r| r.test.matches(name));
    matching.max_by_key(|r| (r.precedence, r.test.priority())).is_some_and(|r| r.strip)
}

/// Whether the text of a typed element is its value.
fn has_simple_content(ty: &Arc<SchemaType>) -> bool {
    let is_untyped = matches!(ty.describe().as_str(), "xs:untyped" | "xs:anyType");
    !is_untyped && ty.text_type().is_some()
}

/// What matters to the children of an element.
struct Open {
    node: Node,
    handle: NodeHandle,
    strip: bool,
    preserve: bool,
    /// Whether an assertion could see the whitespace in the element.
    asserted: bool,
    entity: Option<String>,
}

/// A copy of the tree without whitespace that the stylesheet does not want,
/// and without types if `strip_types` is set. The node is the root.
pub(crate) fn strip(root: &Node, rules: &[SpaceRule], strip_types: bool, budget: &WorkBudget) -> Result<Node> {
    let document = root.document();
    let mut builder = DocumentBuilder::new();
    if root.kind() != NodeKind::Document {
        builder.parentless();
    } else {
        builder.expect_like(document);
    }
    if let Some(uri) = document.document_uri() {
        builder.set_document_uri(uri);
    }
    if let Some(uri) = document.base_uri() {
        builder.set_base_uri(uri);
    }
    for name in document.unparsed_entities() {
        if let Some(entity) = document.unparsed_entity(name) {
            builder.unparsed_entity(name, entity.clone());
        }
    }
    document.skipped_entities().for_each(|name| builder.skipped_entity(name));
    let typed = document.is_typed() && !strip_types;
    let mut open: Vec<Open> = Vec::new();
    for node in root.axis_within(Axis::DescendantOrSelf, budget)? {
        budget.spend(1)?;
        if node.kind() == NodeKind::Document {
            continue;
        }
        let parent = node.parent();
        while open.last().is_some_and(|o| Some(&o.node) != parent.as_ref()) {
            open.pop();
            builder.end_element()?;
        }
        match node.kind() {
            NodeKind::Text => {
                let text = node.string_value_cow();
                budget.spend_text(text.len())?;
                let removed = open.last().is_some_and(|o| o.strip && !o.preserve);
                if !removed || !text.chars().all(is_xml_whitespace) {
                    builder.copy_text(&node);
                }
            }
            NodeKind::Comment => builder.comment(&node.string_value())?,
            NodeKind::ProcessingInstruction => {
                let target = node.name().map(|n| n.local_name().to_owned()).unwrap_or_default();
                builder.processing_instruction(&target, &node.string_value())?;
                let outer = open.last().and_then(|o| o.entity.as_deref());
                if let Some(base) = node.entity_base_uri().filter(|b| Some(*b) != outer) {
                    let handle = builder.last_node();
                    builder.set_node_base_uri(handle, base);
                }
            }
            NodeKind::Element => {
                let outer = open.last();
                let element = copy_element(&mut builder, node, outer, typed, budget)?;
                let ty = if typed { element.node.type_annotation() } else { None };
                let asserted = open.last().is_some_and(|o| o.asserted) || ty.as_ref().is_some_and(|t| t.asserted);
                let strip = strips(&element.node, rules) && !asserted && !ty.as_ref().is_some_and(has_simple_content);
                open.push(Open { strip, asserted, ..element });
            }
            NodeKind::Document | NodeKind::Attribute | NodeKind::Namespace => {}
        }
    }
    for _ in open {
        builder.end_element()?;
    }
    Ok(builder.finish()?.root())
}

/// Opens the copy of an element with its attributes.
fn copy_element(
    builder: &mut DocumentBuilder,
    node: Node,
    outer: Option<&Open>,
    typed: bool,
    budget: &WorkBudget,
) -> Result<Open> {
    let name = node.name().cloned().unwrap_or_else(|| QName::local(""));
    builder.start_element(name, &node.namespace_declarations())?;
    let handle = builder.last_node();
    let entity = node.entity_base_uri().map(str::to_owned);
    if let Some(base) = entity.as_deref().filter(|b| Some(*b) != outer.and_then(|o| o.entity.as_deref())) {
        builder.set_node_base_uri(handle, base);
    }
    if let Some(ty) = typed.then(|| node.type_annotation()).flatten() {
        builder.annotate(handle, &ty, node.is_nilled());
    }
    if node.is_id() {
        builder.mark_id(
            handle,
            outer.map_or(handle, |o| o.handle),
            node.string_value().trim_matches(is_xml_whitespace),
        );
    }
    if node.is_idrefs() {
        builder.mark_idrefs(handle);
    }
    for attribute in node.attributes() {
        let Some(name) = attribute.name() else { continue };
        let value = attribute.string_value_cow();
        budget.spend_text(value.len())?;
        builder.attribute(name.clone(), &value)?;
        let place = builder.last_node();
        if let Some(ty) = typed.then(|| attribute.type_annotation()).flatten() {
            builder.annotate(place, &ty, false);
        }
        if attribute.is_id() {
            builder.mark_id(place, handle, value.trim_matches(is_xml_whitespace));
        }
        if attribute.is_idrefs() {
            builder.mark_idrefs(place);
        }
    }
    let space = node.attribute(Some(namespaces::XML), "space").map(|a| a.string_value());
    let preserve = match space.as_deref() {
        Some("preserve") => true,
        Some("default") => false,
        _ => outer.is_some_and(|o| o.preserve),
    };
    Ok(Open { node, handle, strip: false, preserve, asserted: false, entity })
}

/// Leaves out the same whitespace while a document is read.
pub(crate) struct Stripping {
    source: Box<dyn NodeSource>,
    program: Arc<Program>,
    package: usize,
    open: Vec<Space>,
}

/// What is known about whitespace in an open element.
#[derive(Clone, Copy)]
struct Space {
    /// Whether it is removed.
    strip: bool,
    /// Whether the element and those in it keep it because of `xml:space`.
    preserve: bool,
    /// The same because an assertion could see it.
    asserted: bool,
}

impl Stripping {
    pub fn new(source: Box<dyn NodeSource>, program: Arc<Program>, package: usize) -> Self {
        Self { source, program, package, open: Vec::new() }
    }
}

impl NodeSource for Stripping {
    fn next_event(&mut self) -> Result<Option<NodeEvent>> {
        loop {
            let mut event = self.source.next_event()?;
            match &mut event {
                Some(NodeEvent::Start(start)) => {
                    let package = self.program.packages.get(self.package);
                    if package.is_some_and(|p| p.strip_types) {
                        if let Some(typed) = &mut start.typed {
                            // What is an ID remains one.
                            **typed = Typing { content: typed.content, ..Typing::default() };
                        }
                    }
                    let ty = start.typed.as_ref().and_then(|t| t.element.as_ref());
                    let outer = self.open.last();
                    let asserted = outer.is_some_and(|o| o.asserted) || ty.is_some_and(|t| t.asserted);
                    let strip = !asserted
                        && strips_in(&start.name, package.map(|p| p.spaces.as_slice()).unwrap_or_default())
                        && !ty.is_some_and(has_simple_content);
                    let space = start.attributes.iter().find(|(n, ..)| n.is(Some(namespaces::XML), "space"));
                    let preserve = match space.map(|(_, value, _)| value.as_str()) {
                        Some("preserve") => true,
                        Some("default") => false,
                        _ => outer.is_some_and(|o| o.preserve),
                    };
                    self.open.push(Space { strip, preserve, asserted });
                }
                Some(NodeEvent::End) => {
                    self.open.pop();
                }
                Some(NodeEvent::Text(text))
                    if self.open.last().is_some_and(|o| o.strip && !o.preserve)
                        && text.chars().all(is_xml_whitespace) =>
                {
                    continue;
                }
                _ => {}
            }
            return Ok(event);
        }
    }

    fn unparsed_entities(&self) -> Vec<(String, UnparsedEntity)> {
        self.source.unparsed_entities()
    }

    fn spent(&self) -> u64 {
        self.source.spent()
    }

    fn checkpoint(&self) -> Option<Box<dyn Resume>> {
        let source = self.source.checkpoint()?;
        let (program, package, open) = (Arc::clone(&self.program), self.package, self.open.clone());
        Some(Box::new(StrippingLater { source, program, package, open }))
    }

    fn can_resume(&self) -> bool {
        self.source.can_resume()
    }
}

/// The same from a place in the document.
struct StrippingLater {
    source: Box<dyn Resume>,
    program: Arc<Program>,
    package: usize,
    open: Vec<Space>,
}

impl Resume for StrippingLater {
    fn resume(&self) -> Result<Box<dyn NodeSource>> {
        let (program, open) = (Arc::clone(&self.program), self.open.clone());
        Ok(Box::new(Stripping { source: self.source.resume()?, program, package: self.package, open }))
    }
}

/// The node in `copy`, the result of [`strip`], that stands for `node`.
/// `None` if it was removed.
pub(crate) fn counterpart(node: &Node, copy: &Node) -> Option<Node> {
    let Some(mut top) = node.parent() else { return Some(copy.clone()) };
    let mut path = vec![node.clone()];
    while let Some(next) = top.parent() {
        path.push(top);
        top = next;
    }
    let mut place = copy.clone();
    for step in path.into_iter().rev() {
        place = match step.kind() {
            NodeKind::Attribute | NodeKind::Namespace => same_on(&step, &place)?,
            kind => {
                // Whitespace is the only thing that is missing. A text node
                // of whitespace that is still there comes after the same
                // other nodes.
                let counts = |n: &Node| n.kind() != NodeKind::Text || !is_blank(n);
                let before = step.axis(Axis::PrecedingSibling).filter(counts).count();
                if counts(&step) {
                    place.children().filter(counts).nth(before)?
                } else {
                    let next = match before {
                        0 => place.children().next()?,
                        n => place.children().filter(counts).nth(n - 1)?.axis(Axis::FollowingSibling).next()?,
                    };
                    Some(next).filter(|n| n.kind() == kind && is_blank(n))?
                }
            }
        };
    }
    Some(place)
}

/// The same as [`counterpart`] for many nodes of a tree.
pub(crate) struct Counterparts(HashMap<(u64, u32, u32), Node>);

impl Counterparts {
    pub fn new(root: &Node, copy: &Node, budget: &WorkBudget) -> Result<Self> {
        let mut found = HashMap::new();
        let mut open = vec![(root.clone(), copy.clone())];
        while let Some((node, copy)) = open.pop() {
            let mut copies = copy.children().peekable();
            for child in node.children() {
                budget.spend(1)?;
                let is_blank = |n: &Node| n.kind() == NodeKind::Text && is_blank(n);
                let removed = is_blank(&child) && !copies.peek().is_some_and(is_blank);
                if let Some(copy) = copies.next_if(|_| !removed) {
                    open.push((child, copy));
                }
            }
            found.insert(node.identity(), copy);
        }
        Ok(Self(found))
    }

    pub fn get(&self, node: &Node) -> Option<Node> {
        match node.kind() {
            NodeKind::Attribute | NodeKind::Namespace => {
                let element = self.0.get(&node.parent()?.identity())?;
                same_on(node, element)
            }
            _ => self.0.get(&node.identity()).cloned(),
        }
    }
}

/// The attribute or namespace node of `element` that is like `node`.
fn same_on(node: &Node, element: &Node) -> Option<Node> {
    if node.kind() == NodeKind::Namespace {
        return element.axis(Axis::Namespace).find(|n| n.name() == node.name());
    }
    let name = node.name()?;
    element.attribute(name.namespace(), name.local_name())
}

fn is_blank(node: &Node) -> bool {
    node.string_value().chars().all(is_xml_whitespace)
}
