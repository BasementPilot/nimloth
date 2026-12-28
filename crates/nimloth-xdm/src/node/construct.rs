//! Constructing nodes from items, as the node constructors of XSLT 3.0
//! (§5.7) and XQuery 3.1 (§3.9) do: namespaces are added where names need
//! them, and copied nodes keep theirs. [`Rules`] has what differs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use super::{Axis, LoneNode, NodeHandle};
use crate::atomic::AtomicValue;
use crate::budget::digits_cost;
use crate::{
    AtomicType, Document, DocumentBuilder, Error, Item, Node, NodeKind, QName, Result, SchemaType, WorkBudget,
    namespaces,
};

const XML: &str = namespaces::XML;

/// Namespaces by prefix.
pub type Bindings = BTreeMap<Option<Arc<str>>, Arc<str>>;

/// What the languages do differently when they construct nodes.
#[derive(Debug)]
pub struct Rules {
    /// The code for functions and maps in the content.
    pub function: &'static str,
    /// The code for attributes and namespaces after other content.
    pub late: &'static str,
    /// The code for attributes and namespaces in a document.
    pub in_document: &'static str,
    /// The code for functions and maps in a document.
    pub function_in_document: &'static str,
    /// The code for several attributes with the same name, if not simply the
    /// last one counts.
    pub duplicate: Option<&'static str>,
    /// The code for a default namespace in an element without namespace.
    pub default_namespace: &'static str,
    /// The code for different namespaces with the same prefix.
    pub namespace_conflict: &'static str,
    /// The code for attributes whose values need the namespaces of their
    /// element, and for such elements that are copied without them.
    pub names: &'static str,
    /// Whether copies without types are no IDs or references either.
    pub strip_ids: bool,
    /// Whether an element that is copied without its unused namespaces hides those from further out with the same
    /// prefixes as its own from its descendants.
    pub hides: bool,
    /// Whether elements that a wildcard with `processContents="skip"` allows have the type `xs:anyType` after
    /// validation, and not `xs:untyped`.
    pub types_skipped: bool,
}

/// The rules of XSLT.
pub static XSLT: Rules = Rules {
    function: "XTDE0450",
    late: "XTDE0410",
    in_document: "XTDE0420",
    function_in_document: "XTDE0450",
    duplicate: None,
    default_namespace: "XTDE0440",
    namespace_conflict: "XTDE0430",
    names: "XTTE0950",
    strip_ids: false,
    hides: true,
    // XSLT 3.0 §25.4.1.1. The data model leaves it to `xs:untyped` (XDM 3.1 §3.3.1.1).
    types_skipped: true,
};

/// The rules for the results of transformations: what cannot be in the
/// document node itself is an error of sequence normalization (XSLT §2.3.6.1,
/// Serialization §2).
pub static XSLT_RESULT: Rules = Rules { in_document: "SENR0001", function_in_document: "SENR0001", ..XSLT };

/// The rules of XQuery.
pub static XQUERY: Rules = Rules {
    function: "XQTY0105",
    late: "XQTY0024",
    in_document: "XPTY0004",
    function_in_document: "XQTY0105",
    duplicate: Some("XQDY0025"),
    default_namespace: "XQDY0102",
    namespace_conflict: "XQDY0102",
    names: "XQTY0086",
    strip_ids: true,
    hides: false,
    types_skipped: false,
};

/// An element under construction whose start tag is not complete.
struct Start {
    name: QName,
    namespaces: Bindings,
    /// Where `namespaces` came from when there were so many, or `base`.
    origin: Option<(ScopeOrigin, usize)>,
    /// More namespaces, which are all around the element as well.
    base: Option<Rc<Bindings>>,
    /// Those that it has unless it uses their prefixes otherwise.
    offered: Option<Arc<[Offered]>>,
    attributes: Vec<NewAttribute>,
    /// Where they are by name, if there are many.
    places: HashMap<QName, usize>,
    /// Whether children have the namespaces of this element.
    inherit: bool,
    /// Whether what is copied into it loses its type.
    strip: bool,
    /// Whether the element has those of its parent.
    inherits: Inherits,
    /// Whether it is a constructor directly in that of its parent, which does
    /// not give it the namespaces that only names brought along.
    nested: bool,
    /// Whether it is like a copy: that it has no default namespace is then not changed by the one around it.
    apart: bool,
    ty: Option<Arc<SchemaType>>,
    nilled: bool,
    /// What the element is as a whole, if it is a copy.
    id: Option<String>,
    idrefs: bool,
}

/// What an element has its namespaces from. Elements in it that have them from there too need not look at them again.
#[derive(Clone)]
enum ScopeOrigin {
    /// The element that it is a copy of.
    Copied(Node),
    List(Arc<[Offered]>),
}

impl Start {
    /// Whether it has a default namespace that not only its name brings along.
    fn is_given_default(&self) -> bool {
        self.namespaces.contains_key(&None)
            || self.base.as_ref().is_some_and(|base| base.contains_key(&None))
            || self.offered.iter().any(|offered| offered.iter().any(|(prefix, _)| prefix.is_none()))
    }

    /// The namespaces and what they are from, if there are no others.
    fn take_shared(&mut self) -> Option<(ScopeOrigin, Rc<Bindings>)> {
        let (origin, count) = self.origin.take()?;
        match self.base.take() {
            Some(base) => self.namespaces.is_empty().then_some((origin, base)),
            None => {
                // That was added for an element in no namespace.
                if self.namespaces.get(&None).is_some_and(|uri| uri.is_empty()) {
                    self.namespaces.remove(&None);
                }
                let is_all = self.namespaces.len() == count && count > 0;
                is_all.then(|| (origin, Rc::new(std::mem::take(&mut self.namespaces))))
            }
        }
    }

    /// Where the attribute with a name is. This must be asked before each one is added.
    fn place_of(&mut self, name: &QName) -> Option<usize> {
        /// Up to so many are searched one by one.
        const FEW: usize = 16;
        let count = self.attributes.len();
        if count <= FEW {
            return self.attributes.iter().position(|a| a.name == *name);
        }
        for place in self.places.len()..count {
            if let Some(attribute) = self.attributes.get(place) {
                self.places.insert(attribute.name.clone(), place);
            }
        }
        self.places.get(name).copied()
    }
}

/// The namespaces around a new element that it has as well.
enum Inherits {
    All,
    Nothing,
    /// Those of an element further out: elements copied without their
    /// unused namespaces do not have those of their copied ancestors.
    Outer(Rc<Bindings>),
}

#[derive(Debug)]
struct NewAttribute {
    name: QName,
    value: Box<str>,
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
    /// Those that constructors directly in it have.
    nested: Rc<Bindings>,
    /// Whether the default namespace in `nested` is not for them: only names brought it along.
    bare: bool,
    strip: bool,
    node: NodeHandle,
    /// Whether a sink has its start.
    written: bool,
    /// Offered namespaces that are all in `scope`.
    holds: Option<Arc<[Offered]>>,
    /// Those of `scope` that it was given itself, and what from.
    shared: Option<(ScopeOrigin, Rc<Bindings>)>,
}

/// A namespace that an element gets unless it uses the prefix otherwise.
pub type Offered = (Option<Arc<str>>, Arc<str>);

/// A part of a document that is written while it is constructed.
#[derive(Clone, Debug)]
pub struct TreePart {
    /// The document node. Along the first children there are elements of the
    /// parts before, along the last children those that go on in the next part.
    /// Both have all their attributes, but only the content of this part.
    pub root: Node,
    /// How many elements along the first children started in parts before.
    pub started: usize,
    /// How many elements along the last children do not end in this part. If the
    /// innermost of them has no content yet, it counts as not started.
    pub open: usize,
}

/// The start tag of an element whose names have all their namespaces.
#[derive(Clone, Copy, Debug)]
pub struct StartTag<'a> {
    /// The name.
    pub name: &'a QName,
    /// The namespaces that are not the same as around the element, as in
    /// [`Node::namespace_declarations`].
    pub declarations: &'a [(Option<&'a str>, &'a str)],
    /// Whether its type is one for [text and elements](SchemaType::is_mixed).
    pub is_mixed: bool,
    attributes: &'a [NewAttribute],
}

impl<'a> StartTag<'a> {
    /// The names and values of the attributes.
    pub fn attributes(&self) -> impl Iterator<Item = (&'a QName, &'a str)> + use<'a> {
        self.attributes.iter().map(|a| (&a.name, &*a.value))
    }
}

/// What is added to a document.
#[derive(Clone, Copy, Debug)]
pub enum Markup<'a> {
    /// An element starts.
    Start(StartTag<'a>),
    /// The end of the innermost element.
    End,
    /// A text node or a part of one; never empty.
    Text(&'a str),
    /// The same for text that is not escaped (XSLT 3.0 §26.2).
    Unescaped(&'a str),
    /// A comment with its content.
    Comment(&'a str),
    /// A processing instruction with its name and content.
    ProcessingInstruction(&'a str, &'a str),
}

/// Receives a document in parts, so that it is never in memory as a whole.
pub trait TreeSink {
    /// Whether the document can be taken in parts. `first` is the first
    /// element, and whether there is only white space as text before it. `None`
    /// if that depends on an element that is still to come.
    fn accepts(&mut self, first: Option<(&QName, bool)>) -> Option<bool>;

    /// Whether text nodes can be divided.
    fn divides_text(&self) -> bool;

    /// Takes the next part.
    ///
    /// # Errors
    ///
    /// The part cannot be written.
    fn write(&mut self, part: &TreePart) -> Result<()>;

    /// Whether what follows the first part can come node by node, which needs no
    /// memory for nodes.
    fn takes_markup(&self) -> bool {
        false
    }

    /// Takes what follows, if [`takes_markup`](Self::takes_markup) is true.
    ///
    /// # Errors
    ///
    /// It cannot be written.
    fn markup(&mut self, _markup: &Markup<'_>) -> Result<()> {
        Ok(())
    }

    /// There are no more parts.
    ///
    /// # Errors
    ///
    /// What is left cannot be written.
    fn finish(&mut self) -> Result<()>;
}

/// The state of a tree with a sink.
struct Flow {
    sink: Box<dyn TreeSink>,
    /// How many nodes a part has at least.
    size: usize,
    /// The nodes of the open elements in the parts before.
    kept: usize,
    started: usize,
    /// Whether the sink agreed, and got something.
    begun: bool,
    /// Whether it gets everything node by node now, so that the builder has nothing.
    direct: bool,
}

/// How many bytes of text count as one node for the size of parts.
const TEXT_PER_NODE: usize = 64;

/// A tree under construction.
/// Text is merged, and names get the namespaces they need.
pub struct Tree {
    rules: &'static Rules,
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
    /// How the nodes in items are copied.
    mode: CopyMode,
    flow: Option<Flow>,
    /// The memory for the attributes of the next element.
    spare: Vec<NewAttribute>,
    /// What `xml:base` of the root is relative to, if that is not the base URI of the tree.
    outer_base: Option<Arc<str>>,
    /// How many elements are open around the document node whose content is written.
    inner: Option<usize>,
}

impl std::fmt::Debug for Tree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tree").field("builder", &self.builder).field("document", &self.document).finish_non_exhaustive()
    }
}

impl Tree {
    /// Starts a tree with a document node, or one whose root is the first
    /// element.
    pub fn new(base: Option<&str>, document: bool, rules: &'static Rules) -> Self {
        let mut builder = DocumentBuilder::new();
        if let Some(base) = base {
            builder.set_base_uri(base);
        }
        if !document {
            builder.parentless();
        }
        Self {
            rules,
            builder,
            open: Vec::new(),
            start: None,
            atomic: false,
            written: false,
            document,
            strip: false,
            mode: CopyMode::default(),
            flow: None,
            spare: Vec::new(),
            outer_base: None,
            inner: None,
        }
    }

    /// If the root is an element that gets `xml:base`, that is relative to `base` (XSLT 3.0 §11.9.1).
    pub fn outer_base(&mut self, base: Option<&str>) {
        self.outer_base = base.map(Arc::from);
    }

    /// The content of a new document node follows. Its children take its place here, but it cannot have
    /// attributes (§5.7.1). The result is for [`Tree::end_document`].
    pub fn begin_document(&mut self, original: &Node) -> Option<usize> {
        self.atomic = false;
        if self.open.is_empty() && self.start.is_none() {
            self.copy_entities(original);
        }
        self.inner.replace(self.depth())
    }

    /// The end of what [`Tree::begin_document`] started.
    pub fn end_document(&mut self, outer: Option<usize>) {
        self.atomic = false;
        self.inner = outer;
    }

    /// How many elements are open.
    fn depth(&self) -> usize {
        self.open.len() + usize::from(self.start.is_some())
    }

    /// Whether what comes next is directly in a document node that becomes a part of this tree.
    fn is_in_inner_document(&self) -> bool {
        self.inner.is_some_and(|depth| depth == self.depth())
    }

    /// The root of the tree, with everything closed.
    pub fn finish(mut self) -> Result<Node> {
        self.complete()
    }

    /// The root of the tree, which must not be used any more after that.
    pub fn complete(&mut self) -> Result<Node> {
        self.flush()?;
        if self.flow.as_ref().is_some_and(|f| f.begun && !f.direct) {
            self.pass_on()?;
        }
        if let Some(flow) = self.flow.as_mut().filter(|f| f.begun) {
            flow.sink.finish()?;
        }
        Ok(std::mem::take(&mut self.builder).finish()?.root())
    }

    /// Writes the document to a sink in parts of about `size` nodes, if the sink
    /// accepts it and it has as many. [`Tree::is_written`] tells whether that
    /// happened; the node of [`Tree::finish`] has no content then.
    pub fn write_to(&mut self, sink: Box<dyn TreeSink>, size: usize) {
        self.flow = Some(Flow { sink, size: size.max(1), kept: 0, started: 0, begun: false, direct: false });
    }

    /// Whether there is a sink that may take the content.
    pub fn has_sink(&self) -> bool {
        self.flow.is_some()
    }

    /// Whether a sink has the content.
    pub fn is_written(&self) -> bool {
        self.flow.as_ref().is_some_and(|f| f.begun)
    }

    /// Passes on what is there, if that is enough for a part.
    fn divide(&mut self) -> Result<()> {
        let Some(flow) = self.flow.as_mut().filter(|f| !f.direct) else { return Ok(()) };
        let text = self.builder.text_len();
        if self.builder.len() - flow.kept + text / TEXT_PER_NODE < flow.size
            || text > 0 && !(flow.begun && flow.sink.divides_text())
        {
            return Ok(());
        }
        if !flow.begun {
            match flow.sink.accepts(self.builder.first_element()) {
                Some(true) => flow.begun = true,
                Some(false) => {
                    self.flow = None;
                    return Ok(());
                }
                None => return Ok(()),
            }
        }
        self.pass_on()?;
        // All open elements have content here, so the sink knows them.
        if let Some(flow) = self.flow.as_mut().filter(|f| f.sink.takes_markup()) {
            flow.direct = true;
            self.builder = self.builder.emptied();
        }
        Ok(())
    }

    /// Where the document goes, if not into the builder.
    fn direct(&mut self) -> Option<&mut dyn TreeSink> {
        match &mut self.flow {
            Some(flow) if flow.direct => Some(&mut *flow.sink),
            _ => None,
        }
    }

    #[inline(never)]
    fn pass_on(&mut self) -> Result<()> {
        let Some(flow) = &mut self.flow else { return Ok(()) };
        let (document, handles, has_content) = self.builder.detach()?;
        let count = self.open.len();
        for (i, (open, node)) in self.open.iter_mut().zip(handles).enumerate() {
            open.node = node;
            open.written |= i + 1 < count || has_content;
        }
        flow.kept = self.builder.len();
        let started = self.open.iter().filter(|o| o.written).count();
        let started = std::mem::replace(&mut flow.started, started);
        flow.sink.write(&TreePart { root: document.root(), started, open: count })
    }

    /// Whether nothing was written yet.
    pub fn is_empty(&self) -> bool {
        !self.written
    }

    /// Writes an item as content (§5.7.1).
    pub fn item(&mut self, item: &Item, budget: &WorkBudget) -> Result<()> {
        match item {
            Item::Atomic(value) => {
                budget.spend(digits_cost(value))?;
                let text = value.string_value_cow();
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
            Item::Node(node) => {
                let mode = self.mode;
                self.copy(node, &mode, budget)
            }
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
                let at_top = self.open.is_empty() && self.start.is_none() && self.document;
                let code = match at_top && !self.is_in_inner_document() {
                    true => self.rules.function_in_document,
                    false => self.rules.function,
                };
                Err(Error::new(code, format!("{} cannot be part of a node", item.describe())))
            }
        }
    }

    /// Text that is not empty.
    fn plain(&mut self, text: &str) -> Result<()> {
        self.flush()?;
        self.written = true;
        if let Some(sink) = self.direct() {
            return sink.markup(&Markup::Text(text));
        }
        self.builder.text(text);
        self.divide()
    }

    /// Adds text, which merges with the text before it.
    pub fn text(&mut self, text: &str) -> Result<()> {
        self.atomic = false;
        if text.is_empty() {
            return Ok(());
        }
        self.plain(text)
    }

    /// Text that serializers write as it is (XSLT 3.0 §26.2).
    pub fn unescaped_text(&mut self, text: &str) -> Result<()> {
        self.atomic = false;
        if !text.is_empty() {
            self.flush()?;
            self.written = true;
            if let Some(sink) = self.direct() {
                return sink.markup(&Markup::Unescaped(text));
            }
            self.builder.unescaped_text(text);
        }
        Ok(())
    }

    /// Adds a comment.
    pub fn comment(&mut self, text: &str) -> Result<()> {
        self.atomic = false;
        self.flush()?;
        self.written = true;
        match self.direct() {
            Some(sink) => sink.markup(&Markup::Comment(text)),
            None => self.builder.comment(text),
        }
    }

    /// Adds a processing instruction.
    pub fn processing_instruction(&mut self, name: &str, data: &str) -> Result<()> {
        self.atomic = false;
        self.flush()?;
        self.written = true;
        match self.direct() {
            Some(sink) => sink.markup(&Markup::ProcessingInstruction(name, data)),
            None => self.builder.processing_instruction(name, data),
        }
    }

    /// The error for an attribute or namespace that comes too late.
    fn misplaced(&self, what: &str) -> Error {
        let is_inner = self.is_in_inner_document();
        if is_inner || self.open.is_empty() && self.document {
            let code = if is_inner { XSLT.in_document } else { self.rules.in_document };
            return Error::new(code, format!("{what} cannot be a child of a document node"));
        }
        Error::new(self.rules.late, format!("{what} follows other content of its element"))
    }

    /// Adds an attribute to the element that was started last.
    pub fn attribute(
        &mut self,
        name: &QName,
        value: &str,
        ty: Option<Arc<SchemaType>>,
        (id, idrefs): (bool, bool),
    ) -> Result<()> {
        self.atomic = false;
        let is_inner = self.is_in_inner_document();
        let Some(start) = self.start.as_mut().filter(|_| !is_inner) else {
            return Err(self.misplaced(&format!("the attribute '{}'", name.lexical())));
        };
        let is = |of: &SchemaType| ty.as_ref().is_some_and(|t| t.derives_from(of));
        let id = id || ty.is_some() && is(&SchemaType::of_atomic(AtomicType::Id));
        let idrefs = idrefs
            || ty.is_some()
                && (is(&SchemaType::of_atomic(AtomicType::IdRef))
                    || SchemaType::builtin("IDREFS").is_some_and(|t| is(&t)));
        let ty = if start.strip { None } else { ty };
        let new = NewAttribute { name: name.clone(), value: Box::from(value), ty, id, idrefs };
        let existing = start.place_of(name);
        if let (Some(code), Some(_)) = (self.rules.duplicate, existing) {
            return Err(Error::new(code, format!("there are two attributes '{}'", name.lexical())));
        }
        match existing.and_then(|place| start.attributes.get_mut(place)) {
            Some(existing) => *existing = new,
            None => start.attributes.push(new),
        }
        Ok(())
    }

    /// Adds a namespace to the element that was started last.
    pub fn namespace(&mut self, prefix: Option<&str>, uri: &str) -> Result<()> {
        self.atomic = false;
        let is_inner = self.is_in_inner_document();
        let Some(start) = self.start.as_mut().filter(|_| !is_inner) else {
            return Err(self.misplaced("the namespace node"));
        };
        if prefix == Some("xml") {
            return Ok(());
        }
        if prefix.is_none() && start.name.namespace().is_none() && !uri.is_empty() {
            return Err(Error::new(
                self.rules.default_namespace,
                "an element in no namespace cannot have a default namespace",
            ));
        }
        // Usually it is the same as around the element.
        let around = self.open.last().and_then(|o| binding(&o.scope, prefix)).filter(|(_, bound)| ***bound == *uri);
        let (prefix, shared) = match around {
            Some((prefix, uri)) => (prefix.clone(), Some(Arc::clone(uri))),
            None => (prefix.map(Arc::from), None),
        };
        let known = start.namespaces.get(&prefix);
        if let Some(existing) = known.or_else(|| start.base.as_ref().and_then(|base| base.get(&prefix))) {
            if **existing != *uri {
                let prefix = prefix.as_deref().unwrap_or("the default namespace");
                return Err(Error::new(
                    self.rules.namespace_conflict,
                    format!("there are two different namespaces for {prefix}"),
                ));
            }
            return Ok(());
        }
        start.namespaces.insert(prefix, shared.unwrap_or_else(|| Arc::from(uri)));
        Ok(())
    }

    /// Adds the namespaces that are in scope for a node to the element that was
    /// started last.
    ///
    /// # Errors
    ///
    /// Those of [`Tree::namespace`], and exceeded limits.
    pub fn scope_of(&mut self, node: &Node, budget: &WorkBudget) -> Result<()> {
        let is_same = |origin: &ScopeOrigin| matches!(origin, ScopeOrigin::Copied(source) if !node.has_namespace_declarations() && node.parent().as_ref() == Some(source));
        if let Some(count) = self.share(is_same, || ScopeOrigin::Copied(node.clone())) {
            return budget.spend((count / NAMESPACES_PER_STEP) as u64);
        }
        let namespaces = node.visible_namespaces();
        budget.spend(namespace_steps(namespaces.len()))?;
        let is_first = self.start.as_ref().is_some_and(|start| start.namespaces.is_empty() && start.base.is_none());
        for (prefix, uri) in &namespaces {
            self.namespace(*prefix, uri)?;
        }
        if let Some(start) = self.start.as_mut().filter(|_| is_first) {
            start.origin = Some((ScopeOrigin::Copied(node.clone()), namespaces.len()));
        }
        Ok(())
    }

    /// Adds the namespaces in a list to the element that was started last. Elements in each other that share the list
    /// take no time for it.
    ///
    /// # Errors
    ///
    /// Those of [`Tree::namespace`], and exceeded limits.
    pub fn namespaces(&mut self, list: &Arc<[Offered]>, budget: &WorkBudget) -> Result<()> {
        let is_same = |origin: &ScopeOrigin| matches!(origin, ScopeOrigin::List(known) if Arc::ptr_eq(known, list));
        if self.share(is_same, || ScopeOrigin::List(Arc::clone(list))).is_some() {
            return Ok(());
        }
        budget.spend(namespace_steps(list.len()).saturating_sub((list.len() / NAMESPACES_PER_STEP) as u64))?;
        let is_first = self.start.as_ref().is_some_and(|start| start.namespaces.is_empty() && start.base.is_none());
        for (prefix, uri) in &**list {
            self.namespace(prefix.as_deref(), uri)?;
        }
        if let Some(start) = self.start.as_mut().filter(|_| is_first) {
            start.origin = Some((ScopeOrigin::List(Arc::clone(list)), list.len()));
        }
        Ok(())
    }

    /// Gives the element that was started last the namespaces that the one around it was given, if they are from the
    /// same place. Returns how many these are.
    fn share(
        &mut self,
        is_same: impl FnOnce(&ScopeOrigin) -> bool,
        origin: impl FnOnce() -> ScopeOrigin,
    ) -> Option<usize> {
        if self.is_in_inner_document() {
            return None;
        }
        let start = self.start.as_mut().filter(|start| start.namespaces.is_empty() && start.base.is_none())?;
        let (_, base) = self.open.last()?.shared.as_ref().filter(|(origin, _)| is_same(origin))?;
        // That is an error, or the name is another one.
        if start.name.namespace().is_none() && base.contains_key(&None) {
            return None;
        }
        self.atomic = false;
        start.origin = Some((origin(), base.len()));
        start.base = Some(Rc::clone(base));
        Some(base.len())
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

    /// Gives the element that was just started namespaces that it has unless
    /// it uses their prefixes otherwise.
    pub fn offer_namespaces(&mut self, namespaces: &[Offered]) {
        let before = self.start.as_ref().and_then(|start| start.offered.clone());
        self.offer(&before.iter().flat_map(|before| before.iter()).chain(namespaces).cloned().collect());
    }

    /// The same with a list that elements within each other share. It takes no time for each of them then.
    pub fn offer(&mut self, namespaces: &Arc<[Offered]>) {
        if let Some(start) = &mut self.start {
            start.offered = Some(Arc::clone(namespaces)).filter(|namespaces| !namespaces.is_empty());
        }
    }

    /// Separates atomic values: the next one is not joined to the last one
    /// with a space.
    pub fn separate(&mut self) {
        self.atomic = false;
    }

    /// Changes how the nodes in items are copied.
    pub fn copy_with(&mut self, mode: CopyMode) {
        self.mode = mode;
    }

    /// Lets what is copied into the document lose its type.
    pub fn strip_types(&mut self) {
        self.strip = true;
    }

    /// Notes that the element that was started last is made by a constructor
    /// directly in that of its parent.
    pub fn nested(&mut self) {
        if let Some(start) = &mut self.start {
            start.nested = true;
        }
    }

    /// Notes that the element that was started last is like a copy with all its namespaces: if it has no default
    /// namespace, that is so within its parent as well (XQuery 3.1 §3.9.1.3).
    pub fn apart(&mut self) {
        if let Some(start) = &mut self.start {
            start.apart = true;
        }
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
            origin: None,
            base: None,
            offered: None,
            attributes: std::mem::take(&mut self.spare),
            places: HashMap::new(),
            inherit,
            strip: false,
            inherits,
            nested: false,
            apart: false,
            ty,
            nilled,
            id: None,
            idrefs: false,
        });
        Ok(())
    }

    /// Closes the element that was started last.
    pub fn end(&mut self) -> Result<()> {
        self.atomic = false;
        self.flush()?;
        self.open.pop();
        if let Some(sink) = self.direct() {
            return sink.markup(&Markup::End);
        }
        self.builder.end_element()?;
        self.divide()
    }

    /// Completes the start tag.
    fn flush(&mut self) -> Result<()> {
        match self.start.take() {
            Some(start) => self.flush_start(start),
            None => Ok(()),
        }
    }

    /// The namespaces of an element, if they are just those around it, also for
    /// its children.
    fn same_scope(&mut self, start: &Start) -> Option<(Rc<Bindings>, bool)> {
        if !matches!(start.inherits, Inherits::All) || !start.inherit {
            return None;
        }
        let open = self.open.last_mut()?;
        let inherited = if start.nested { &open.nested } else { &open.passes };
        let scope = Rc::ptr_eq(inherited, &open.scope).then_some(&open.scope)?;
        // Then the default namespace around it is not one for the constructors in it.
        let bare =
            (start.apart || (start.nested && open.bare)) && binding(scope, None).is_some() && !start.is_given_default();
        if bare && !(start.name.prefix().is_none() && start.name.namespace().is_some()) {
            return None;
        }
        let bound = |prefix: Option<&str>, uri: &str| binding(scope, prefix).is_some_and(|(_, u)| **u == *uri);
        let name = match start.name.namespace() {
            None => start.name.prefix().is_none() && binding(scope, None).is_none(),
            Some(uri) => uri != XML && bound(start.name.prefix(), uri),
        };
        let fits =
            name && start.attributes.iter().all(|a| match (a.name.namespace(), a.name.prefix()) {
                (None, _) => true,
                (Some(uri), Some(prefix)) => {
                    if uri == XML {
                        prefix == "xml"
                    } else {
                        bound(Some(prefix), uri)
                    }
                }
                (Some(_), None) => false,
            }) && start.namespaces.iter().all(|(p, u)| bound(p.as_deref(), u));
        if !fits {
            return None;
        }
        let scope = Rc::clone(scope);
        if let Some(offered) = &start.offered {
            let is_known = open.holds.as_ref().is_some_and(|holds| Arc::ptr_eq(holds, offered));
            if !is_known && !offered.iter().all(|(p, u)| bound(p.as_deref(), u)) {
                return None;
            }
            open.holds = Some(Arc::clone(offered));
        }
        Some((scope, bare))
    }

    fn flush_start(&mut self, mut start: Start) -> Result<()> {
        let Some((scope, bare)) = self.same_scope(&start) else { return self.flush_with_namespaces(start) };
        let shared = start.take_shared();
        let Start { name, attributes, ty, nilled, id, idrefs, strip, .. } = start;
        let node = self.write_start(name, &[], attributes, (ty, nilled, id, idrefs))?;
        let (passes, nested) = (Rc::clone(&scope), Rc::clone(&scope));
        let holds = self.open.last().and_then(|open| open.holds.clone());
        self.open.push(Open { scope, passes, nested, bare, strip, node, written: false, holds, shared });
        Ok(())
    }

    /// Every name has a namespace node, and the prefixes are unique (§5.7.3).
    #[inline(never)]
    fn flush_with_namespaces(&mut self, mut start: Start) -> Result<()> {
        let (outer, inherited) = match self.open.last() {
            Some(open) if start.nested => {
                let mut nested = Rc::clone(&open.nested);
                if open.bare {
                    Rc::make_mut(&mut nested).remove(&None);
                }
                (Rc::clone(&open.scope), nested)
            }
            Some(open) => (Rc::clone(&open.scope), Rc::clone(&open.passes)),
            None => {
                let empty = Rc::new(Bindings::new());
                (Rc::clone(&empty), empty)
            }
        };
        let inherited = match &start.inherits {
            Inherits::All => inherited,
            Inherits::Nothing => Rc::new(Bindings::new()),
            Inherits::Outer(scope) => Rc::clone(scope),
        };
        if let Some(base) = start.base.take() {
            for (prefix, uri) in &*base {
                start.namespaces.entry(prefix.clone()).or_insert_with(|| Arc::clone(uri));
            }
        }
        let mut given: BTreeSet<Option<Arc<str>>> = start.namespaces.keys().cloned().collect();
        let name = Prefixes::new(None).fix_name(&start.name, &mut start.namespaces);
        for (prefix, uri) in start.offered.take().iter().flat_map(|offered| offered.iter()) {
            if start.namespaces.get(prefix).is_none_or(|bound| bound == uri) {
                given.insert(prefix.clone());
            }
            start.namespaces.entry(prefix.clone()).or_insert_with(|| Arc::clone(uri));
        }
        if start.apart && inherited.contains_key(&None) && !start.namespaces.contains_key(&None) {
            start.namespaces.insert(None, Arc::from(""));
            given.insert(None);
        }
        let mut attributes = std::mem::take(&mut start.attributes);
        let mut prefixes = Prefixes::new(Some(&*inherited));
        for attribute in &mut attributes {
            attribute.name = prefixes.fix_attribute(&attribute.name, &mut start.namespaces);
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
        let whole = (start.ty.take(), start.nilled, start.id.take(), start.idrefs);
        let has_no_namespace = name.namespace().is_none();
        let element = self.write_start(name, &list, attributes, whole)?;
        let passes = if start.inherit {
            Rc::clone(&scope)
        } else {
            // What the element has itself does not come from around it for its descendants either, nor the default
            // namespace if it is in none (XSLT 3.0 §5.7.1).
            let mut passes = Rc::clone(&inherited);
            let default = has_no_namespace.then_some(None);
            for prefix in start.namespaces.keys().cloned().chain(default) {
                if passes.contains_key(&prefix) {
                    Rc::make_mut(&mut passes).remove(&prefix);
                }
            }
            passes
        };
        let mut nested = Rc::clone(&passes);
        if start.inherit {
            for (prefix, uri) in &start.namespaces {
                // Nor does a copy get a default namespace from around it.
                let around = inherited.get(prefix).filter(|_| prefix.is_some() || !start.apart);
                if around == Some(uri) || given.contains(prefix) {
                    continue;
                }
                let nested = Rc::make_mut(&mut nested);
                match around {
                    Some(uri) => nested.insert(prefix.clone(), Arc::clone(uri)),
                    None => nested.remove(prefix),
                };
            }
        }
        let (strip, shared) = (start.strip, start.take_shared());
        let bare = false;
        self.open.push(Open { scope, passes, nested, bare, strip, node: element, written: false, holds: None, shared });
        Ok(())
    }

    /// Writes a start tag with names that are complete, and what is known about the
    /// element as a whole: its type, whether it is nilled, its ID, whether it refers to
    /// some.
    fn write_start(
        &mut self,
        name: QName,
        declarations: &[(Option<&str>, &str)],
        mut attributes: Vec<NewAttribute>,
        (ty, nilled, id, idrefs): (Option<Arc<SchemaType>>, bool, Option<String>, bool),
    ) -> Result<NodeHandle> {
        if let Some(base) = self.outer_base.take_if(|_| self.open.is_empty()) {
            if attributes.iter().any(|a| a.name.is(Some(namespaces::XML), "base")) {
                self.builder.set_base_uri(&base);
            }
        }
        if let Some(sink) = self.direct() {
            for attribute in attributes.iter_mut().filter(|a| a.name.is(Some(namespaces::XML), "id")) {
                // As the builder does it (xml:id §4).
                attribute.value = crate::chars::collapse_whitespace(&attribute.value).into();
            }
            let is_mixed = ty.is_some_and(|ty| ty.is_mixed());
            sink.markup(&Markup::Start(StartTag { name: &name, declarations, is_mixed, attributes: &attributes }))?;
            attributes.clear();
            self.spare = attributes;
            return Ok(self.builder.last_node());
        }
        self.builder.start_element(name, declarations)?;
        let element = self.builder.last_node();
        if let Some(ty) = &ty {
            self.builder.annotate(element, ty, nilled);
        }
        if let Some(id) = &id {
            let owner = self.open.last().map_or(element, |o| o.node);
            self.builder.mark_id(element, owner, crate::chars::trim_xml_whitespace(id));
        }
        if idrefs {
            self.builder.mark_idrefs(element);
        }
        for NewAttribute { name, value, ty, id, idrefs } in attributes.drain(..) {
            let own = (id && !name.is(Some(namespaces::XML), "id")).then(|| value.clone());
            self.builder.typed_attribute(name, &value, super::AttributeType::Untyped)?;
            let node = self.builder.last_node();
            if let Some(ty) = ty {
                self.builder.annotate(node, &ty, false);
            }
            if let Some(id) = own {
                self.builder.mark_id(node, element, crate::chars::trim_xml_whitespace(&id));
            }
            if idrefs {
                self.builder.mark_idrefs(node);
            }
        }
        self.spare = attributes;
        Ok(element)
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
        let keep = |node: &Node| if mode.strip || !node.document().is_typed() { None } else { node.type_annotation() };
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
                self.atomic = false;
                let length = node.string_value_cow().len();
                budget.spend_text(length)?;
                if length > 0 {
                    self.flush()?;
                    self.written = true;
                    match self.direct() {
                        Some(sink) => return write_text(node, sink),
                        None => self.builder.copy_text(node),
                    }
                }
                Ok(())
            }
            NodeKind::Comment => self.comment(&node.string_value_cow()),
            NodeKind::ProcessingInstruction => {
                let name = node.name().map(|n| n.local_name().to_owned()).unwrap_or_default();
                self.processing_instruction(&name, &node.string_value())
            }
            NodeKind::Attribute => {
                let Some(name) = node.name() else { return Ok(()) };
                let ids =
                    if mode.strip && self.rules.strip_ids { (false, false) } else { (node.is_id(), node.is_idrefs()) };
                self.attribute(name, &node.string_value_cow(), keep(node), ids)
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
            if let Some(start) = self.start.as_mut().filter(|_| !(mode.strip && self.rules.strip_ids)) {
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
            None => (mode.inherit, Inherits::All),
            Some(_) if !mode.inherit => (false, Inherits::Nothing),
            Some(_) if mode.namespaces => (true, Inherits::All),
            Some(outer) => (true, Inherits::Outer(Rc::clone(outer))),
        };
        // Then the children have what comes from further out, but not where this element has another namespace.
        let inherits =
            if mode.inherit && !mode.namespaces && self.rules.hides { (false, Inherits::All) } else { inherits };
        self.start_typed(name, inherits, ty, typed && node.is_nilled())?;
        if mode.namespaces {
            if is_top {
                self.scope_of(node, budget)?;
                if mode.inherit && !self.rules.hides {
                    self.apart();
                }
            } else if mode.inherit {
                for (prefix, uri) in node.namespace_declarations() {
                    // `xmlns=""` where there is no default namespace says nothing: the tree is the same without it.
                    if uri.is_empty() && !has_around(node, prefix) {
                        continue;
                    }
                    let prefix: Option<Arc<str>> = prefix.map(Arc::from);
                    // What the element does not have although its parent has it comes from around the copy, except in
                    // XSLT. That there is no default namespace is like a namespace (XQuery 3.1 §3.9.1.3).
                    let around = outer.filter(|_| uri.is_empty() && prefix.is_some() && !self.rules.hides);
                    let uri = around.and_then(|outer| outer.get(&prefix)).cloned().unwrap_or_else(|| Arc::from(uri));
                    if let Some(start) = &mut self.start {
                        start.namespaces.insert(prefix, uri);
                    }
                }
            } else {
                self.scope_of(node, budget)?;
            }
        }
        for attribute in node.attributes() {
            let Some(name) = attribute.name() else { continue };
            let value = attribute.string_value_cow();
            budget.spend_text(value.len())?;
            let ty = if typed { attribute.type_annotation() } else { None };
            let ids = if mode.strip && self.rules.strip_ids {
                (false, false)
            } else {
                (attribute.is_id(), attribute.is_idrefs())
            };
            self.attribute(name, &value, ty, ids)?;
        }
        Ok(())
    }
}

/// Whether the prefix has a namespace where the element is.
fn has_around(element: &Node, prefix: Option<&str>) -> bool {
    let mut above = element.parent();
    while let Some(node) = above {
        if let Some((_, uri)) = node.namespace_declarations().iter().find(|(known, _)| *known == prefix) {
            return !uri.is_empty();
        }
        above = node.parent();
    }
    false
}

/// Writes a text node with what is unescaped in it.
fn write_text(node: &Node, sink: &mut dyn TreeSink) -> Result<()> {
    let text = node.string_value_cow();
    let mut end = 0;
    for part in node.unescaped_parts() {
        let before = text.get(end..part.start).unwrap_or_default();
        if !before.is_empty() {
            sink.markup(&Markup::Text(before))?;
        }
        sink.markup(&Markup::Unescaped(text.get(part.clone()).unwrap_or_default()))?;
        end = part.end;
    }
    match text.get(end..).unwrap_or_default() {
        "" => Ok(()),
        rest => sink.markup(&Markup::Text(rest)),
    }
}

/// How nodes are copied.
#[derive(Clone, Copy, Debug)]
pub struct CopyMode {
    /// Whether copied elements keep the namespaces they do not use.
    pub namespaces: bool,
    /// Whether the copy gets the namespaces of the element that it becomes a child of.
    pub inherit: bool,
    /// Whether type annotations are removed.
    pub strip: bool,
}

impl Default for CopyMode {
    fn default() -> Self {
        Self { namespaces: true, inherit: true, strip: false }
    }
}

/// Whether the typed value of a node contains a QName or NOTATION.
fn has_name_value(node: &Node) -> bool {
    node.document().is_typed()
        && node.type_annotation().is_some()
        && node.typed_value().is_ok_and(|values| {
            values.iter().any(|v| matches!(v.plain(), AtomicValue::QName(_) | AtomicValue::Notation(_)))
        })
}

/// Whether a node or something in it has a QName or NOTATION as its value,
/// so that its namespaces must be copied with it.
fn is_namespace_sensitive(node: &Node, budget: &WorkBudget) -> Result<bool> {
    if !node.document().is_typed() {
        return Ok(false);
    }
    for node in node.axis_within(Axis::DescendantOrSelf, budget)? {
        budget.spend(1)?;
        if node.kind() == NodeKind::Element && (has_name_value(&node) || node.attributes().any(|a| has_name_value(&a)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Checks that a node that keeps its type also keeps the namespaces that its
/// values need. An attribute never does.
///
/// # Errors
///
/// `XTTE0950` or `XQTY0086`.
pub fn check_copy(node: &Node, mode: &CopyMode, rules: &Rules, budget: &WorkBudget) -> Result<()> {
    if mode.strip {
        return Ok(());
    }
    match node.kind() {
        NodeKind::Attribute if has_name_value(node) => {
            Err(Error::new(rules.names, "the attribute has names that need the namespaces of its element"))
        }
        NodeKind::Document | NodeKind::Element if !mode.namespaces && is_namespace_sensitive(node, budget)? => {
            Err(Error::new(rules.names, "the node has names that need its namespaces"))
        }
        _ => Ok(()),
    }
}

/// Usually elements have less namespaces than this, and the step for the element is enough.
const NAMESPACES_PER_STEP: usize = 16;

/// The steps for giving an element so many namespaces. Those beyond what documents have take what they cost.
pub fn namespace_steps(count: usize) -> u64 {
    const MANY: usize = 64;
    (count / NAMESPACES_PER_STEP + count.saturating_sub(MANY) / 4) as u64
}

/// Up to so many namespaces are searched one by one.
const FEW_BINDINGS: usize = 16;

/// What a prefix is bound to.
fn binding<'a>(scope: &'a Bindings, prefix: Option<&str>) -> Option<(&'a Option<Arc<str>>, &'a Arc<str>)> {
    if scope.len() > FEW_BINDINGS {
        return scope.get_key_value(&prefix.map(Arc::from));
    }
    scope.iter().find(|(p, _)| p.as_deref() == prefix)
}

/// Finds prefixes for names in the start tag of an element.
struct Prefixes<'a> {
    /// The namespaces around the element.
    around: Option<&'a Bindings>,
    /// The first prefix for each namespace, once a name needs another one than its own: those of the element
    /// and those around it.
    known: Option<[HashMap<Arc<str>, Arc<str>>; 2]>,
    /// The next number for prefixes that begin with a text.
    next: HashMap<String, usize>,
}

impl<'a> Prefixes<'a> {
    fn new(around: Option<&'a Bindings>) -> Self {
        Self { around, known: None, next: HashMap::new() }
    }

    fn bind(&mut self, namespaces: &mut Bindings, prefix: Option<Arc<str>>, uri: &str) {
        let uri: Arc<str> = Arc::from(uri);
        if let (Some([own, _]), Some(prefix)) = (&mut self.known, &prefix) {
            let first = own.entry(Arc::clone(&uri)).or_insert_with(|| Arc::clone(prefix));
            if *prefix < *first {
                *first = Arc::clone(prefix);
            }
        }
        namespaces.insert(prefix, uri);
    }

    /// Binds the prefix of an element name. If another namespace already has
    /// the prefix, the element gets a new one.
    fn fix_name(&mut self, name: &QName, namespaces: &mut Bindings) -> QName {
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
                self.bind(namespaces, prefix, uri);
                name.clone()
            }
            Some(existing) if **existing == *uri => name.clone(),
            Some(_) => {
                let prefix = self.free(name.prefix(), uri, namespaces);
                QName::with_prefix(Some(&prefix), Some(uri), name.local_name())
            }
        }
    }

    /// Binds the prefix of an attribute name.
    fn fix_attribute(&mut self, name: &QName, namespaces: &mut Bindings) -> QName {
        let Some(uri) = name.namespace() else { return name.clone() };
        if uri == XML {
            return QName::with_prefix(Some("xml"), Some(uri), name.local_name());
        }
        if let Some(prefix) = name.prefix() {
            let key: Option<Arc<str>> = Some(Arc::from(prefix));
            match namespaces.get(&key) {
                None => {
                    self.bind(namespaces, key, uri);
                    return name.clone();
                }
                Some(existing) if **existing == *uri => return name.clone(),
                Some(_) => {}
            }
        }
        let prefix = self.free(name.prefix(), uri, namespaces);
        QName::with_prefix(Some(&prefix), Some(uri), name.local_name())
    }

    /// A prefix for `uri`: one that is already bound to it or a new one.
    fn free(&mut self, wanted: Option<&str>, uri: &str, namespaces: &mut Bindings) -> String {
        let around = self.around;
        let [own, outer] = self.known.get_or_insert_with(|| {
            let by_uri = |bindings: &Bindings| {
                let mut known = HashMap::new();
                for (prefix, uri) in bindings {
                    if let Some(prefix) = prefix {
                        known.entry(Arc::clone(uri)).or_insert_with(|| Arc::clone(prefix));
                    }
                }
                known
            };
            [by_uri(namespaces), around.map(by_uri).unwrap_or_default()]
        });
        if let Some(prefix) = own.get(uri) {
            return prefix.to_string();
        }
        if let Some(prefix) = outer.get(uri).filter(|p| !namespaces.contains_key(&Some(Arc::clone(p)))).cloned() {
            // From now on it cannot get another namespace here.
            self.bind(namespaces, Some(Arc::clone(&prefix)), uri);
            return prefix.to_string();
        }
        let stem = wanted.map_or_else(|| "ns".to_owned(), |wanted| format!("{wanted}_"));
        // Those before were taken, and still are.
        let mut number = self.next.get(&stem).copied().unwrap_or_default();
        loop {
            let candidate = format!("{stem}{number}");
            let key: Option<Arc<str>> = Some(Arc::from(candidate.as_str()));
            number += 1;
            if !namespaces.contains_key(&key) && !around.is_some_and(|a| a.contains_key(&key)) {
                self.next.insert(stem, number);
                self.bind(namespaces, key, uri);
                return candidate;
            }
        }
    }
}

/// A document with a copy of an element.
pub fn copy_to_document(element: &Node) -> Result<Document> {
    let budget = WorkBudget::unlimited();
    let base = element.outer_base_uri_within(&budget)?;
    let mut tree = Tree::new(base.as_deref(), true, &XSLT);
    tree.copy(element, &CopyMode::default(), &budget)?;
    Ok(tree.finish()?.document().clone())
}

/// A copy of a node that is the root of its own tree.
///
/// It keeps its base URI, but `xml:base` is relative to `outer`, that of the
/// instruction (§11.9.2). Without `outer` the base URI stays in any case.
pub fn copy_alone(node: &Node, mode: &CopyMode, outer: Option<&str>, budget: &WorkBudget) -> Result<Node> {
    let base = match outer.filter(|_| node.attribute(Some(namespaces::XML), "base").is_some()) {
        Some(outer) => Some(outer.to_owned()),
        None => node.outer_base_uri_within(budget)?,
    };
    let value = || node.string_value_within(budget);
    let lone = |lone: LoneNode<'_>| DocumentBuilder::lone(lone, base.as_deref());
    match node.kind() {
        NodeKind::Document | NodeKind::Element => {
            let mut tree = Tree::new(base.as_deref(), node.kind() == NodeKind::Document, &XSLT);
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
pub fn annotated_attribute(node: &Node, ty: &Arc<SchemaType>) -> Result<Node> {
    let Some(name) = node.name() else { return Ok(node.clone()) };
    DocumentBuilder::lone_typed(name, &node.string_value(), ty, node.base_uri().as_deref())
}

/// A copy of an element without child elements, with the type `ty`.
pub fn annotated_element(node: &Node, ty: &Arc<SchemaType>) -> Result<Node> {
    let Some(name) = node.name() else { return Ok(node.clone()) };
    let mut builder = DocumentBuilder::new();
    if let Some(base) = node.outer_base_uri_within(&WorkBudget::unlimited())? {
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
