//! Constructing nodes (§5.7, §5.7.3): the items of a sequence constructor
//! become the content of an element or document, or stay as they are.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use pegnix_xdm::node::Axis;
use pegnix_xdm::{
    AtomicType, Document, DocumentBuilder, Error, Item, LoneNode, Node, NodeHandle, NodeKind, QName, Result,
    SchemaType, Sequence, WorkBudget, namespaces,
};

const XML: &str = namespaces::XML;

/// Namespaces by prefix.
pub(crate) type Bindings = BTreeMap<Option<Arc<str>>, Arc<str>>;

/// Where instructions write their results.
pub(crate) enum Out {
    /// A sequence of items.
    Items(Vec<Item>),
    /// The content of a document or element under construction.
    Tree(Box<Tree>),
}

impl Out {
    pub fn items() -> Self {
        Out::Items(Vec::new())
    }

    /// A document node under construction.
    pub fn document(base: Option<&str>) -> Self {
        Out::Tree(Box::new(Tree::new(base, true)))
    }

    /// The items written so far; those of a tree are its root.
    pub fn finish(self) -> Result<Sequence> {
        match self {
            Out::Items(items) => Ok(Sequence::from_vec(items)),
            Out::Tree(tree) => Ok(Sequence::one(Item::Node(tree.finish()?))),
        }
    }

    pub fn item(&mut self, item: &Item, budget: &WorkBudget) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(item.clone());
                Ok(())
            }
            Out::Tree(tree) => tree.item(item, budget),
        }
    }

    pub fn sequence(&mut self, value: &Sequence, budget: &WorkBudget) -> Result<()> {
        budget.spend_items(value.len())?;
        for item in value.iter() {
            self.item(item, budget)?;
        }
        Ok(())
    }

    /// A text node; one without characters vanishes in a tree.
    pub fn text(&mut self, text: &str, base: Option<&str>) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(Item::Node(DocumentBuilder::lone(LoneNode::Text(text), base)?));
                Ok(())
            }
            Out::Tree(tree) => tree.text(text),
        }
    }

    pub fn attribute(
        &mut self,
        name: &QName,
        value: &str,
        ty: Option<&Arc<SchemaType>>,
        base: Option<&str>,
    ) -> Result<()> {
        match self {
            Out::Items(items) => {
                let node = DocumentBuilder::lone(LoneNode::Attribute(name, value), base)?;
                let node = match ty {
                    Some(ty) => annotated_attribute(&node, ty)?,
                    None => node,
                };
                items.push(Item::Node(node));
                Ok(())
            }
            Out::Tree(tree) => tree.attribute(name, value, ty.cloned(), (false, false)),
        }
    }

    pub fn namespace(&mut self, prefix: Option<&str>, uri: &str) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(Item::Node(DocumentBuilder::lone(LoneNode::Namespace(prefix, uri), None)?));
                Ok(())
            }
            Out::Tree(tree) => tree.namespace(prefix, uri),
        }
    }

    pub fn comment(&mut self, text: &str, base: Option<&str>) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(Item::Node(DocumentBuilder::lone(LoneNode::Comment(text), base)?));
                Ok(())
            }
            Out::Tree(tree) => tree.comment(text),
        }
    }

    pub fn processing_instruction(&mut self, name: &str, data: &str, base: Option<&str>) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(Item::Node(DocumentBuilder::lone(LoneNode::ProcessingInstruction(name, data), base)?));
                Ok(())
            }
            Out::Tree(tree) => tree.processing_instruction(name, data),
        }
    }
}

/// An element under construction whose start tag is not complete.
struct Start {
    name: QName,
    namespaces: Bindings,
    attributes: Vec<NewAttribute>,
    /// Whether children have the namespaces of this element.
    inherit: bool,
    /// Whether what is copied into it loses its type.
    strip: bool,
    /// Whether the element has those of its parent.
    inherits: Inherits,
    ty: Option<Arc<SchemaType>>,
    nilled: bool,
    /// What the element is as a whole, if it is a copy.
    id: Option<String>,
    idrefs: bool,
}

/// The namespaces around a new element that it has as well.
enum Inherits {
    All,
    Nothing,
    /// Those of an element further out: elements copied without their
    /// unused namespaces do not have those of their copied ancestors.
    Outer(Rc<Bindings>),
}

struct NewAttribute {
    name: QName,
    value: String,
    ty: Option<Arc<SchemaType>>,
    /// Whether the original was an ID or held references.
    id: bool,
    idrefs: bool,
}

/// An open element.
struct Open {
    /// All its namespaces.
    scope: Rc<Bindings>,
    /// Those that its children have as well: without `inherit`, only the ones
    /// that it has from further out.
    passes: Rc<Bindings>,
    strip: bool,
    node: NodeHandle,
}

/// A tree under construction.
pub(crate) struct Tree {
    builder: DocumentBuilder,
    open: Vec<Open>,
    start: Option<Start>,
    /// Whether the last item was an atomic value.
    atomic: bool,
    /// Whether something other than atomic values was written, or any text.
    written: bool,
    /// Whether the root is a document node.
    document: bool,
    /// Whether what is copied into the document loses its type.
    strip: bool,
}

impl Tree {
    pub fn new(base: Option<&str>, document: bool) -> Self {
        let mut builder = DocumentBuilder::new();
        if let Some(base) = base {
            builder.set_base_uri(base);
        }
        if !document {
            builder.parentless();
        }
        Self { builder, open: Vec::new(), start: None, atomic: false, written: false, document, strip: false }
    }

    pub fn finish(mut self) -> Result<Node> {
        self.flush()?;
        Ok(self.builder.finish()?.root())
    }

    /// Whether nothing was written yet.
    pub fn is_empty(&self) -> bool {
        !self.written
    }

    /// Writes an item as content (§5.7.1).
    pub fn item(&mut self, item: &Item, budget: &WorkBudget) -> Result<()> {
        match item {
            Item::Atomic(value) => {
                let text = value.string_value();
                budget.spend_text(text.len())?;
                if self.atomic {
                    self.plain(" ")?;
                }
                if !text.is_empty() {
                    self.plain(&text)?;
                }
                self.atomic = true;
                Ok(())
            }
            Item::Node(node) => self.copy(node, &CopyMode::default(), budget),
            Item::Array(array) => {
                // Deeply nested arrays do not grow the stack.
                let mut open: Vec<Item> = array.members().iter().rev().flat_map(|m| m.iter().rev().cloned()).collect();
                while let Some(item) = open.pop() {
                    budget.spend(1)?;
                    match item {
                        Item::Array(inner) => {
                            open.extend(inner.members().iter().rev().flat_map(|m| m.iter().rev().cloned()));
                        }
                        other => self.item(&other, budget)?,
                    }
                }
                Ok(())
            }
            Item::Map(_) | Item::Function(_) => {
                Err(Error::new("XTDE0450", format!("{} cannot be part of a node", item.describe())))
            }
        }
    }

    /// Text that is not empty.
    fn plain(&mut self, text: &str) -> Result<()> {
        self.flush()?;
        self.builder.text(text);
        self.written = true;
        Ok(())
    }

    pub fn text(&mut self, text: &str) -> Result<()> {
        self.atomic = false;
        if text.is_empty() {
            return Ok(());
        }
        self.plain(text)
    }

    pub fn comment(&mut self, text: &str) -> Result<()> {
        self.atomic = false;
        self.flush()?;
        self.written = true;
        self.builder.comment(text)
    }

    pub fn processing_instruction(&mut self, name: &str, data: &str) -> Result<()> {
        self.atomic = false;
        self.flush()?;
        self.written = true;
        self.builder.processing_instruction(name, data)
    }

    /// The error for an attribute or namespace that comes too late.
    fn misplaced(&self, what: &str) -> Error {
        if self.open.is_empty() && self.document {
            return Error::new("XTDE0420", format!("{what} cannot be a child of a document node"));
        }
        Error::new("XTDE0410", format!("{what} follows other content of its element"))
    }

    pub fn attribute(
        &mut self,
        name: &QName,
        value: &str,
        ty: Option<Arc<SchemaType>>,
        (id, idrefs): (bool, bool),
    ) -> Result<()> {
        self.atomic = false;
        let Some(start) = &mut self.start else {
            return Err(self.misplaced(&format!("the attribute '{}'", name.lexical())));
        };
        let is = |of: &SchemaType| ty.as_ref().is_some_and(|t| t.derives_from(of));
        let id = id || is(&SchemaType::of_atomic(AtomicType::Id));
        let idrefs = idrefs
            || is(&SchemaType::of_atomic(AtomicType::IdRef))
            || SchemaType::builtin("IDREFS").is_some_and(|t| is(&t));
        let ty = if start.strip { None } else { ty };
        let new = NewAttribute { name: name.clone(), value: value.to_owned(), ty, id, idrefs };
        // The last of several attributes of the same name counts.
        match start.attributes.iter_mut().find(|a| a.name == *name) {
            Some(existing) => *existing = new,
            None => start.attributes.push(new),
        }
        Ok(())
    }

    pub fn namespace(&mut self, prefix: Option<&str>, uri: &str) -> Result<()> {
        self.atomic = false;
        let Some(start) = &mut self.start else {
            return Err(self.misplaced("the namespace node"));
        };
        if prefix == Some("xml") {
            return Ok(());
        }
        if prefix.is_none() && start.name.namespace().is_none() && !uri.is_empty() {
            return Err(Error::new("XTDE0440", "an element in no namespace cannot have a default namespace"));
        }
        let prefix: Option<Arc<str>> = prefix.map(Arc::from);
        if let Some(existing) = start.namespaces.get(&prefix) {
            if **existing != *uri {
                let prefix = prefix.as_deref().unwrap_or("the default namespace");
                return Err(Error::new("XTDE0430", format!("there are two different namespaces for {prefix}")));
            }
            return Ok(());
        }
        start.namespaces.insert(prefix, Arc::from(uri));
        Ok(())
    }

    /// Opens an element. With `preserve` its type is `xs:anyType`, and what
    /// is copied into it keeps its type.
    pub fn start(&mut self, name: &QName, inherit: bool, preserve: bool) -> Result<()> {
        let ty = preserve.then(SchemaType::any_type);
        self.start_typed(name, (inherit, Inherits::All), ty, false)?;
        if let Some(start) = &mut self.start {
            start.strip = !preserve;
        }
        Ok(())
    }

    /// Lets what is copied into the document lose its type.
    pub fn strip_types(&mut self) {
        self.strip = true;
    }

    fn start_typed(
        &mut self,
        name: &QName,
        (inherit, inherits): (bool, Inherits),
        ty: Option<Arc<SchemaType>>,
        nilled: bool,
    ) -> Result<()> {
        self.atomic = false;
        self.flush()?;
        self.written = true;
        self.start = Some(Start {
            name: name.clone(),
            namespaces: Bindings::new(),
            attributes: Vec::new(),
            inherit,
            strip: false,
            inherits,
            ty,
            nilled,
            id: None,
            idrefs: false,
        });
        Ok(())
    }

    pub fn end(&mut self) -> Result<()> {
        self.atomic = false;
        self.flush()?;
        self.open.pop();
        self.builder.end_element()
    }

    /// Completes the start tag: every name has a namespace node, and the
    /// prefixes are unique (§5.7.3).
    fn flush(&mut self) -> Result<()> {
        let Some(mut start) = self.start.take() else { return Ok(()) };
        let empty = Rc::new(Bindings::new());
        let (outer, inherited) = match self.open.last() {
            Some(open) => (Rc::clone(&open.scope), Rc::clone(&open.passes)),
            None => (Rc::clone(&empty), Rc::clone(&empty)),
        };
        let inherited = match &start.inherits {
            Inherits::All => inherited,
            Inherits::Nothing => empty,
            Inherits::Outer(scope) => Rc::clone(scope),
        };
        let name = fix_name(&start.name, &mut start.namespaces, None);
        let mut attributes = std::mem::take(&mut start.attributes);
        for attribute in &mut attributes {
            attribute.name = fix_attribute(&attribute.name, &mut start.namespaces, Some(&*inherited));
        }
        // What is not the same as around the element.
        let mut declarations: Vec<(Option<Arc<str>>, Arc<str>)> = Vec::new();
        for (prefix, uri) in &start.namespaces {
            match outer.get(prefix) {
                Some(existing) if existing == uri => {}
                None if uri.is_empty() => {}
                _ => declarations.push((prefix.clone(), Arc::clone(uri))),
            }
        }
        if !Rc::ptr_eq(&outer, &inherited) {
            for prefix in outer.keys().filter(|p| !start.namespaces.contains_key(*p)) {
                let uri = inherited.get(prefix).cloned().unwrap_or_else(|| Arc::from(""));
                if outer.get(prefix) != Some(&uri) {
                    declarations.push((prefix.clone(), uri));
                }
            }
            for (prefix, uri) in &*inherited {
                if !outer.contains_key(prefix) && !start.namespaces.contains_key(prefix) {
                    declarations.push((prefix.clone(), Arc::clone(uri)));
                }
            }
        }
        let scope = if declarations.is_empty() {
            outer
        } else {
            let mut scope = (*outer).clone();
            for (prefix, uri) in &declarations {
                if uri.is_empty() {
                    scope.remove(prefix);
                } else {
                    scope.insert(prefix.clone(), Arc::clone(uri));
                }
            }
            Rc::new(scope)
        };
        let list: Vec<(Option<&str>, &str)> = declarations.iter().map(|(p, u)| (p.as_deref(), &**u)).collect();
        self.builder.start_element(name, &list)?;
        let element = self.builder.last_node();
        if let Some(ty) = &start.ty {
            self.builder.annotate(element, ty, start.nilled);
        }
        if let Some(id) = &start.id {
            let owner = self.open.last().map_or(element, |o| o.node);
            self.builder.mark_id(element, owner, pegnix_xdm::chars::trim_xml_whitespace(id));
        }
        if start.idrefs {
            self.builder.mark_idrefs(element);
        }
        for NewAttribute { name, value, ty, id, idrefs } in attributes {
            let is_xml_id = name.is(Some(namespaces::XML), "id");
            self.builder.attribute(name, &value)?;
            let node = self.builder.last_node();
            if let Some(ty) = ty {
                self.builder.annotate(node, &ty, false);
            }
            if id && !is_xml_id {
                self.builder.mark_id(node, element, pegnix_xdm::chars::trim_xml_whitespace(&value));
            }
            if idrefs {
                self.builder.mark_idrefs(node);
            }
        }
        let passes = if start.inherit { Rc::clone(&scope) } else { inherited };
        self.open.push(Open { scope, passes, strip: start.strip, node: element });
        Ok(())
    }

    /// Copies the unparsed entities of a document.
    pub fn copy_entities(&mut self, document: &Node) {
        let document = document.document();
        for name in document.unparsed_entities() {
            if let Some(entity) = document.unparsed_entity(name) {
                self.builder.unparsed_entity(name, entity.clone());
            }
        }
    }

    /// Copies a node into the tree.
    pub fn copy(&mut self, node: &Node, mode: &CopyMode, budget: &WorkBudget) -> Result<()> {
        let strip = match (&self.start, self.open.last()) {
            (Some(start), _) => start.strip,
            (None, Some(open)) => open.strip,
            (None, None) => self.strip,
        };
        let mode = &CopyMode { strip: mode.strip || strip, ..*mode };
        let keep =
            |node: &Node| if mode.strip { None } else { node.type_annotation().filter(|_| node.document().is_typed()) };
        match node.kind() {
            NodeKind::Document => {
                // Its children take its place.
                self.atomic = false;
                for child in node.children() {
                    self.copy(&child, mode, budget)?;
                }
                if self.open.is_empty() {
                    self.copy_entities(node);
                }
                Ok(())
            }
            NodeKind::Text => {
                let text = node.string_value();
                budget.spend_text(text.len())?;
                self.text(&text)
            }
            NodeKind::Comment => self.comment(&node.string_value()),
            NodeKind::ProcessingInstruction => {
                let name = node.name().map(|n| n.local_name().to_owned()).unwrap_or_default();
                self.processing_instruction(&name, &node.string_value())
            }
            NodeKind::Attribute => {
                let Some(name) = node.name() else { return Ok(()) };
                self.attribute(name, &node.string_value(), keep(node), (node.is_id(), node.is_idrefs()))
            }
            NodeKind::Namespace => self.namespace(node.name().map(QName::local_name), &node.string_value()),
            NodeKind::Element => self.copy_element(node, mode, budget),
        }
    }

    /// Copies an element with all its descendants, without recursion.
    fn copy_element(&mut self, top: &Node, mode: &CopyMode, budget: &WorkBudget) -> Result<()> {
        let mut open: Vec<Node> = Vec::new();
        self.flush()?;
        let outer = match self.open.last() {
            Some(open) => Rc::clone(&open.passes),
            None => Rc::default(),
        };
        let close = |tree: &mut Self, open: &mut Vec<Node>, parent: Option<&Node>| -> Result<()> {
            while open.last().is_some_and(|last| Some(last) != parent) {
                open.pop();
                tree.end()?;
            }
            Ok(())
        };
        for node in top.axis_within(Axis::DescendantOrSelf, budget)? {
            budget.spend(1)?;
            let is_top = node == *top;
            if !is_top {
                close(self, &mut open, node.parent().as_ref())?;
            }
            if node.kind() != NodeKind::Element {
                self.copy(&node, mode, budget)?;
                continue;
            }
            self.copy_start(&node, (!is_top).then_some(&outer), mode, budget)?;
            if let Some(start) = &mut self.start {
                start.id = node.is_id().then(|| node.string_value());
                start.idrefs = node.is_idrefs();
            }
            open.push(node);
        }
        close(self, &mut open, None)
    }

    /// Opens a copy of an element without its children.
    pub fn copy_shell(&mut self, node: &Node, budget: &WorkBudget) -> Result<()> {
        self.copy_start(node, None, &CopyMode::default(), budget)
    }

    /// The start tag of a copied element with its attributes. `outer` are
    /// the namespaces around the copy, if the parent is copied as well.
    fn copy_start(
        &mut self,
        node: &Node,
        outer: Option<&Rc<Bindings>>,
        mode: &CopyMode,
        budget: &WorkBudget,
    ) -> Result<()> {
        let is_top = outer.is_none();
        let Some(name) = node.name() else { return Ok(()) };
        let typed = !mode.strip && node.document().is_typed();
        let ty = if typed { node.type_annotation() } else { None };
        let inherits = match outer {
            None => Inherits::All,
            Some(_) if !mode.inherit => Inherits::Nothing,
            Some(_) if mode.namespaces => Inherits::All,
            Some(outer) => Inherits::Outer(Rc::clone(outer)),
        };
        self.start_typed(name, (mode.inherit, inherits), ty, typed && node.is_nilled())?;
        if mode.namespaces {
            if is_top {
                for (prefix, uri) in node.in_scope_namespaces() {
                    self.namespace(prefix.as_deref(), &uri)?;
                }
            } else if mode.inherit {
                for (prefix, uri) in node.namespace_declarations() {
                    if let Some(start) = &mut self.start {
                        start.namespaces.insert(prefix.map(Arc::from), Arc::from(uri));
                    }
                }
            } else {
                for (prefix, uri) in node.in_scope_namespaces() {
                    self.namespace(prefix.as_deref(), &uri)?;
                }
            }
        }
        for attribute in node.attributes() {
            let Some(name) = attribute.name() else { continue };
            let value = attribute.string_value();
            budget.spend_text(value.len())?;
            let ty = if typed { attribute.type_annotation() } else { None };
            self.attribute(name, &value, ty, (attribute.is_id(), attribute.is_idrefs()))?;
        }
        Ok(())
    }
}

/// How nodes are copied.
pub(crate) struct CopyMode {
    /// Whether copied elements keep the namespaces they do not use.
    pub namespaces: bool,
    pub inherit: bool,
    /// Whether type annotations are removed.
    pub strip: bool,
}

impl Default for CopyMode {
    fn default() -> Self {
        Self { namespaces: true, inherit: true, strip: false }
    }
}

/// Binds the prefix of an element name. If another namespace already has
/// the prefix, the element gets a new one.
fn fix_name(name: &QName, namespaces: &mut Bindings, around: Option<&Bindings>) -> QName {
    let Some(uri) = name.namespace() else {
        // No default namespace applies to the element.
        namespaces.insert(None, Arc::from(""));
        return QName::local(name.local_name());
    };
    if uri == XML {
        return QName::with_prefix(Some("xml"), Some(uri), name.local_name());
    }
    let prefix: Option<Arc<str>> = name.prefix().map(Arc::from);
    match namespaces.get(&prefix) {
        None => {
            namespaces.insert(prefix, Arc::from(uri));
            name.clone()
        }
        Some(existing) if **existing == *uri => name.clone(),
        Some(_) => {
            let prefix = free_prefix(name.prefix(), uri, namespaces, around);
            QName::with_prefix(Some(&prefix), Some(uri), name.local_name())
        }
    }
}

/// Binds the prefix of an attribute name.
fn fix_attribute(name: &QName, namespaces: &mut Bindings, around: Option<&Bindings>) -> QName {
    let Some(uri) = name.namespace() else { return name.clone() };
    if uri == XML {
        return QName::with_prefix(Some("xml"), Some(uri), name.local_name());
    }
    if let Some(prefix) = name.prefix() {
        let key: Option<Arc<str>> = Some(Arc::from(prefix));
        match namespaces.get(&key) {
            None => {
                namespaces.insert(key, Arc::from(uri));
                return name.clone();
            }
            Some(existing) if **existing == *uri => return name.clone(),
            Some(_) => {}
        }
    }
    let prefix = free_prefix(name.prefix(), uri, namespaces, around);
    QName::with_prefix(Some(&prefix), Some(uri), name.local_name())
}

/// A prefix for `uri`: one that is already bound to it or a new one.
fn free_prefix(wanted: Option<&str>, uri: &str, namespaces: &mut Bindings, around: Option<&Bindings>) -> String {
    let known =
        |bindings: &Bindings| bindings.iter().find(|(p, u)| p.is_some() && ***u == *uri).and_then(|(p, _)| p.clone());
    if let Some(prefix) = known(namespaces) {
        return prefix.to_string();
    }
    if let Some(prefix) = around.and_then(known).filter(|p| !namespaces.contains_key(&Some(Arc::clone(p)))) {
        return prefix.to_string();
    }
    let stem = wanted.unwrap_or("ns");
    let mut i = 0usize;
    loop {
        let candidate = format!("{stem}{}{i}", if wanted.is_some() { "_" } else { "" });
        let key: Option<Arc<str>> = Some(Arc::from(candidate.as_str()));
        let taken = namespaces.contains_key(&key) || around.is_some_and(|a| a.contains_key(&key));
        if !taken {
            namespaces.insert(key, Arc::from(uri));
            return candidate;
        }
        i += 1;
    }
}

/// A document with a copy of an element.
pub(crate) fn copy_to_document(element: &Node) -> Result<Document> {
    let base = element.base_uri();
    let mut tree = Tree::new(base.as_deref(), true);
    tree.copy(element, &CopyMode::default(), &WorkBudget::unlimited())?;
    Ok(tree.finish()?.document().clone())
}

/// A copy of a node that is the root of its own tree.
///
/// It keeps its base URI, but `xml:base` is relative to that of the
/// instruction (§11.9.2).
pub(crate) fn copy_alone(node: &Node, mode: &CopyMode, outer: Option<&str>, budget: &WorkBudget) -> Result<Node> {
    let base = if node.attribute(Some(namespaces::XML), "base").is_some() {
        outer.map(str::to_owned)
    } else {
        node.base_uri()
    };
    let value = || node.string_value_within(budget);
    let lone = |lone: LoneNode<'_>| DocumentBuilder::lone(lone, base.as_deref());
    match node.kind() {
        NodeKind::Document | NodeKind::Element => {
            let mut tree = Tree::new(base.as_deref(), node.kind() == NodeKind::Document);
            tree.copy(node, mode, budget)?;
            tree.finish()
        }
        NodeKind::Text => lone(LoneNode::Text(&value()?)),
        NodeKind::Comment => lone(LoneNode::Comment(&value()?)),
        NodeKind::ProcessingInstruction => {
            lone(LoneNode::ProcessingInstruction(node.name().map(QName::local_name).unwrap_or_default(), &value()?))
        }
        NodeKind::Namespace => lone(LoneNode::Namespace(node.name().map(QName::local_name), &value()?)),
        NodeKind::Attribute => {
            let Some(name) = node.name() else { return Ok(node.clone()) };
            let copy = lone(LoneNode::Attribute(name, &value()?))?;
            match node.type_annotation().filter(|_| !mode.strip && node.document().is_typed()) {
                Some(ty) => annotated_attribute(&copy, &ty),
                None => Ok(copy),
            }
        }
    }
}

/// A copy of a parentless attribute with a type.
pub(crate) fn annotated_attribute(node: &Node, ty: &Arc<SchemaType>) -> Result<Node> {
    let Some(name) = node.name() else { return Ok(node.clone()) };
    DocumentBuilder::lone_typed(name, &node.string_value(), ty, node.base_uri().as_deref())
}

/// A copy of an element without child elements, with the type `ty`.
pub(crate) fn annotated_element(node: &Node, ty: &Arc<SchemaType>) -> Result<Node> {
    let Some(name) = node.name() else { return Ok(node.clone()) };
    let mut builder = DocumentBuilder::new();
    if let Some(base) = node.base_uri() {
        builder.set_base_uri(&base);
    }
    builder.parentless();
    let namespaces = node.in_scope_namespaces();
    let namespaces: Vec<_> = namespaces
        .iter()
        .filter(|(prefix, _)| prefix.as_deref() != Some("xml"))
        .map(|(prefix, uri)| (prefix.as_deref(), uri.as_str()))
        .collect();
    builder.start_element(name.clone(), &namespaces)?;
    builder.annotate(builder.last_node(), ty, false);
    for attribute in node.attributes() {
        if let Some(name) = attribute.name() {
            builder.attribute(name.clone(), &attribute.string_value())?;
        }
    }
    for child in node.children() {
        match child.kind() {
            NodeKind::Text => builder.text(&child.string_value()),
            NodeKind::Comment => builder.comment(&child.string_value())?,
            NodeKind::ProcessingInstruction => {
                let target = child.name().map(|n| n.local_name().to_owned()).unwrap_or_default();
                builder.processing_instruction(&target, &child.string_value())?;
            }
            _ => {}
        }
    }
    builder.end_element()?;
    Ok(builder.finish()?.root())
}
