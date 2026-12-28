//! Building schema components from schema documents (XSD 1.1 Part 1 §3).
//!
//! Global components get their ids first, so references never depend on
//! the order of definitions. Types are then built on demand, base types
//! before derived ones; anonymous types of elements are queued instead of
//! being built recursively. Constraints that need several finished
//! components are checked last (`check.rs`).

mod check;
mod complex;
mod declarations;
mod simple;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::schema::{Content, TypeOwner, Variety};
use nimloth_xdm::stack::{DEFAULT_STACK_BUDGET, StackGuard, with_budget};
use nimloth_xdm::{
    AtomicType, AtomicValue, Error, ErrorCategory, Integer, Node, QName, Result, SchemaType, WorkBudget, namespaces,
};

use crate::facets::{Bound, Facet, Facets, Timezone, WhiteSpace};
use crate::identity::Constraint;
use crate::loader::{ComponentKind, Definition, Loader, token};
use crate::model::{
    ANY_TYPE, AttributeDecl, AttributeId, AttributeUse, ComplexDef, Components, ConstraintId, ContentType, Derivations,
    ElementDecl, ElementId, Particle, SimpleDef, Term, TypeDef, TypeId, TypeKind,
};
use crate::syntax::{local, schema_error};
use crate::wildcard::{Process, Wildcard};

/// Where a piece of a schema document stands.
#[derive(Clone)]
pub(crate) struct Scope {
    /// The document whose defaults apply.
    document: usize,
    /// Set within a definition that redefines another one of the same name.
    redefinition: Option<Rc<Redefinition>>,
}

impl Scope {
    /// The scope of nested declarations: there, the name of a redefined
    /// component means the new definition.
    fn plain(&self) -> Scope {
        Scope { document: self.document, redefinition: None }
    }
}

struct Redefinition {
    space: ComponentKind,
    name: QName,
    previous: Definition,
    /// The redefined type.
    type_id: Option<TypeId>,
    /// Whether a group referred to the definition it replaces.
    used: std::cell::Cell<usize>,
}

/// How far a component has been built.
enum Progress {
    Waiting(Source),
    Active,
    Done,
}

/// The definition of a type.
#[derive(Clone)]
struct Source {
    node: Node,
    scope: Scope,
    name: Option<QName>,
}

/// The attributes of a complex type or attribute group, including those of
/// the groups it refers to.
#[derive(Clone, Default)]
struct AttributeSet {
    uses: Vec<AttributeUse>,
    prohibited: Vec<QName>,
    wildcard: Option<Wildcard>,
}

/// The attribute declarations directly within one element.
struct AttributeParts {
    uses: Vec<AttributeUse>,
    prohibited: Vec<QName>,
    wildcard: Option<Wildcard>,
    /// The referenced attribute groups.
    groups: Vec<(Node, Scope)>,
}

/// A value constraint that waits for the element's type.
struct PendingValue {
    element: ElementId,
    fixed: bool,
    text: String,
    node: Node,
}

/// An identity constraint that refers to another one.
struct PendingReference {
    constraint: ConstraintId,
    refer: QName,
    node: Node,
}

/// An `xs:key ref="..."` on an element.
struct PendingConstraint {
    element: ElementId,
    name: QName,
    kind: String,
    node: Node,
}

pub(crate) struct Builder<'a> {
    loader: Loader<'a>,
    schema: Components,
    types: Vec<Progress>,
    /// Types queued for building.
    queue: Vec<TypeId>,
    type_nodes: HashMap<TypeId, Node>,
    element_nodes: HashMap<ElementId, Node>,
    element_progress: HashMap<ElementId, Progress>,
    attribute_progress: HashMap<AttributeId, Progress>,
    /// Finished model groups, and `None` while one is being read.
    groups: HashMap<QName, Option<Particle>>,
    attribute_parts: HashMap<(Node, usize), Rc<AttributeParts>>,
    uses: u32,
    /// Redefined groups must restrict the original.
    group_restrictions: Vec<(Particle, Particle, Node)>,
    attribute_restrictions: Vec<(AttributeSet, AttributeSet, Node)>,
    constraint_names: HashMap<QName, ConstraintId>,
    values: Vec<PendingValue>,
    references: Vec<PendingReference>,
    constraint_references: Vec<PendingConstraint>,
    guard: StackGuard,
    /// What is left for the static checks of content models.
    work: Cell<usize>,
    /// What is left for checking default and fixed values, whose types can
    /// have patterns and assertions.
    value_steps: Cell<u64>,
    /// Whether restrictions can declare what the base type allows only through
    /// a strict wildcard, and whether the current check permits it.
    allow_undeclared: bool,
    tolerant: bool,
    /// What was permitted only for that reason, and the types that are left out.
    warnings: Vec<Error>,
    /// Types that are not in the schema because of a facet that is not known, with that facet.
    left_out: HashMap<QName, String>,
}

/// The most steps spent on the default and fixed values of a schema.
const MAX_VALUE_STEPS: u64 = 50_000_000;

/// Builds the components of all loaded schema documents. The errors are those
/// that `allow_undeclared` turns into warnings.
pub(crate) fn build(loader: Loader<'_>, allow_undeclared: bool) -> Result<(Components, Vec<Error>)> {
    let mut b = Builder {
        loader,
        schema: Components::default(),
        types: Vec::new(),
        queue: Vec::new(),
        type_nodes: HashMap::new(),
        element_nodes: HashMap::new(),
        element_progress: HashMap::new(),
        attribute_progress: HashMap::new(),
        groups: HashMap::new(),
        attribute_parts: HashMap::new(),
        uses: 0,
        group_restrictions: Vec::new(),
        attribute_restrictions: Vec::new(),
        constraint_names: HashMap::new(),
        values: Vec::new(),
        references: Vec::new(),
        constraint_references: Vec::new(),
        guard: StackGuard::new(DEFAULT_STACK_BUDGET),
        work: Cell::new(check::MAX_WORK),
        value_steps: Cell::new(MAX_VALUE_STEPS),
        allow_undeclared,
        tolerant: false,
        warnings: Vec::new(),
        left_out: HashMap::new(),
    };
    // Assertions are compiled in the middle of the types that have them.
    with_budget(DEFAULT_STACK_BUDGET, move || {
        b.guard = StackGuard::new(DEFAULT_STACK_BUDGET);
        b.leave_out();
        b.builtins();
        b.allocate();
        let order = b.loader.order.clone();
        for (space, name) in &order {
            b.build_global(*space, name)?;
            b.drain()?;
        }
        b.finish()
    })
}

/// The error for a type whose definition needs the type itself (§3.4.6.1,
/// §3.16.6.1, §3.16.6.2).
fn circular_type(node: &Node) -> Error {
    if !crate::syntax::is_schema_element(node, "simpleType") {
        return schema_error("ct-props-correct.3", "the type is derived from itself", node);
    }
    if node.children().any(|c| crate::syntax::is_schema_element(&c, "union")) {
        return schema_error("cos-st-restricts.3.3", "the type is a member of itself", node);
    }
    schema_error("st-props-correct.2", "the type is derived from itself", node)
}

fn xs(local: &str) -> QName {
    QName::with_prefix(Some("xs"), Some(namespaces::XS), local)
}

impl<'a> Builder<'a> {
    fn budget(&self) -> &'a WorkBudget {
        self.loader.budget
    }

    /// Runs `work` on a value in the schema, within the limit for all of
    /// them. The outer error is that of the host's budget.
    fn with_value<T>(&self, work: impl FnOnce(&WorkBudget) -> Result<T>) -> Result<Result<T>> {
        let left = self.value_steps.get();
        let mut spent = 0;
        let result = self.budget().within(left, |budget| {
            let result = work(budget);
            spent = budget.spent();
            result
        });
        self.value_steps.set(left.saturating_sub(spent));
        result
    }

    /// Removes simple types with facets that are not known: they are no error, but not in the schema, and references to
    /// them lead nowhere (§3.16.2, §3.16.6.1).
    fn leave_out(&mut self) {
        let Builder { loader, left_out, warnings, .. } = self;
        loader.order.retain(|(space, name)| {
            let mut definition =
                loader.definitions.get(&(*space, name.clone())).filter(|_| *space == ComponentKind::Type);
            while let Some(d) = definition {
                let is_simple = crate::syntax::is_schema_element(&d.node, "simpleType");
                if let Some(facet) = is_simple.then(|| crate::syntax::unknown_facet_in(&d.node)).flatten() {
                    let facet_name = facet.name().map(QName::readable).unwrap_or_default();
                    let message = format!(
                        "the type {} is not in the schema: the facet {facet_name} is not known",
                        name.readable()
                    );
                    warnings.push(schema_error("st-props-correct.5", message, &facet));
                    left_out.insert(name.clone(), facet_name);
                    return false;
                }
                definition = d.redefines.as_deref();
            }
            true
        });
    }

    /// Registers the built-in types and attributes (§3.2.7, §3.4.7, §3.16.7).
    fn builtins(&mut self) {
        let any = Particle { min: 0, max: None, term: Term::Wildcard(Arc::new(Wildcard::any(Process::Lax))) };
        let any_type = ComplexDef {
            is_abstract: false,
            block: Derivations::NONE,
            final_set: Derivations::NONE,
            method: Derivations::RESTRICTION,
            content: ContentType::Complex {
                mixed: true,
                particle: Particle::once(Term::Sequence(Arc::new(vec![any]))),
                open: None,
            },
            attributes: Vec::new(),
            wildcard: Some(Wildcard::any(Process::Lax)),
            assertions: Vec::new(),
            model: None,
            local_elements: HashMap::new(),
        };
        self.add_builtin("anyType", None, TypeKind::Complex(Box::new(any_type)));
        let simple = |method, facets| {
            TypeKind::Simple(SimpleDef { final_set: Derivations::NONE, method, facets: Arc::new(facets) })
        };
        self.add_builtin("anySimpleType", Some(ANY_TYPE), simple(Derivations::RESTRICTION, Facets::default()));
        let mut pending: Vec<AtomicType> = nimloth_xdm::atomic::ALL_TYPES.to_vec();
        pending.push(AtomicType::Notation);
        pending.retain(|t| *t != AtomicType::UntypedAtomic);
        while !pending.is_empty() {
            pending.retain(|t| {
                let base = t.parent().map_or("anySimpleType", AtomicType::local_name);
                let Some(base) = self.schema.type_names.get(&xs(base)).copied() else { return true };
                let white_space = match t {
                    AtomicType::String | AtomicType::AnyAtomic => Facet { value: WhiteSpace::Preserve, fixed: false },
                    AtomicType::NormalizedString => Facet { value: WhiteSpace::Replace, fixed: false },
                    t if t.derives_from(AtomicType::String) => Facet { value: WhiteSpace::Collapse, fixed: false },
                    _ => Facet { value: WhiteSpace::Collapse, fixed: true },
                };
                let (min, max) = t.integer_bounds();
                let bound = |value: Option<i128>| {
                    let value = AtomicValue::Integer(Integer::from_i128(value?), AtomicType::Integer);
                    Some(Facet { value: Bound { value, inclusive: true, is_other_fixed: false }, fixed: false })
                };
                let facets = Facets {
                    white_space: Some(white_space),
                    min: bound(min),
                    max: bound(max),
                    fraction_digits: t.is_integer().then_some(Facet { value: 0, fixed: true }),
                    timezone: (*t == AtomicType::DateTimeStamp)
                        .then_some(Facet { value: Timezone::Required, fixed: true }),
                    ..Facets::default()
                };
                self.add_builtin(t.local_name(), Some(base), simple(Derivations::RESTRICTION, facets));
                false
            });
        }
        let any_simple = self.schema.type_names.get(&xs("anySimpleType")).copied();
        for name in ["NMTOKENS", "IDREFS", "ENTITIES"] {
            let facets = Facets {
                white_space: Some(Facet { value: WhiteSpace::Collapse, fixed: true }),
                min_length: Some(Facet { value: 1, fixed: false }),
                ..Facets::default()
            };
            self.add_builtin(name, any_simple, simple(Derivations::LIST, facets));
        }
        // xs:error: a union without members, so without values (§3.16.7.3).
        let error = Arc::new(SchemaType {
            name: Some(xs("error")),
            base: SchemaType::builtin("anySimpleType"),
            variety: Variety::Union(Vec::new()),
            restricted_union: false,
            simple: None,
            owner: None,
            asserted: false,
        });
        self.add_type(error, any_simple, simple(Derivations::UNION, Facets::default()));
        // Other than NMTOKENS and its like, this list can be empty (§3.2.7.3).
        let facets =
            Facets { white_space: Some(Facet { value: WhiteSpace::Collapse, fixed: true }), ..Facets::default() };
        let location = Arc::new(SchemaType {
            name: None,
            base: SchemaType::builtin("anySimpleType"),
            variety: Variety::List(SchemaType::of_atomic(AtomicType::AnyUri)),
            restricted_union: false,
            simple: Some(Arc::new(facets.clone())),
            owner: None,
            asserted: false,
        });
        let locations = self.add_type(location, any_simple, simple(Derivations::LIST, facets));
        for (name, ty) in
            [("type", "QName"), ("nil", "boolean"), ("schemaLocation", ""), ("noNamespaceSchemaLocation", "anyURI")]
        {
            let ty = self.schema.type_names.get(&xs(ty)).copied().unwrap_or(locations);
            self.builtin_attribute(QName::with_prefix(Some("xsi"), Some(namespaces::XSI), name), ty);
        }
    }

    fn builtin_attribute(&mut self, name: QName, ty: TypeId) -> AttributeId {
        let id = AttributeId(self.schema.attributes.len() as u32);
        self.schema.attributes.push(AttributeDecl { name: name.clone(), ty, value: None, inheritable: false });
        self.schema.attribute_names.insert(name, id);
        id
    }

    fn add_builtin(&mut self, name: &str, base: Option<TypeId>, kind: TypeKind) {
        let xdm = SchemaType::builtin(name).unwrap_or_else(SchemaType::any_type);
        self.add_type(xdm, base, kind);
    }

    fn add_type(&mut self, xdm: Arc<SchemaType>, base: Option<TypeId>, kind: TypeKind) -> TypeId {
        let id = TypeId(self.schema.types.len() as u32);
        if let Some(name) = &xdm.name {
            self.schema.type_names.insert(name.clone(), id);
        }
        self.schema.types.push(TypeDef { xdm, base, kind });
        self.types.push(Progress::Done);
        id
    }

    /// Reserves the id of a type that is built later.
    fn reserve_type(&mut self, source: Source) -> TypeId {
        let id = TypeId(self.schema.types.len() as u32);
        let kind = TypeKind::Simple(SimpleDef {
            final_set: Derivations::NONE,
            method: Derivations::RESTRICTION,
            facets: Arc::default(),
        });
        self.type_nodes.insert(id, source.node.clone());
        self.schema.types.push(TypeDef { xdm: SchemaType::any_type(), base: None, kind });
        self.types.push(Progress::Waiting(source));
        id
    }

    /// An anonymous type; it is built when the queue is drained.
    fn anonymous_type(&mut self, node: &Node, scope: &Scope) -> TypeId {
        let id = self.reserve_type(Source { node: node.clone(), scope: scope.clone(), name: None });
        self.queue.push(id);
        id
    }

    fn scope_of(&mut self, space: ComponentKind, name: &QName, definition: &Definition) -> Scope {
        let redefinition = definition.redefines.as_ref().map(|previous| {
            let type_id = (space == ComponentKind::Type).then(|| {
                let scope = self.scope_of(space, name, previous);
                // The redefined type has no name of its own any more.
                let id = self.reserve_type(Source { node: previous.node.clone(), scope, name: None });
                self.queue.push(id);
                id
            });
            Rc::new(Redefinition {
                space,
                name: name.clone(),
                previous: (**previous).clone(),
                type_id,
                used: std::cell::Cell::new(0),
            })
        });
        Scope { document: definition.document, redefinition }
    }

    /// Gives every global component an id.
    fn allocate(&mut self) {
        for (space, name) in self.loader.order.clone() {
            let Some(definition) = self.loader.definitions.get(&(space, name.clone())).cloned() else { continue };
            match space {
                // The schema for schemas also describes built-in types; those
                // are present in every schema and stay as they are (§3.4.7).
                ComponentKind::Type if self.schema.type_names.contains_key(&name) => {}
                ComponentKind::Type => {
                    let scope = self.scope_of(space, &name, &definition);
                    let id = self.reserve_type(Source { node: definition.node, scope, name: Some(name.clone()) });
                    self.schema.type_names.insert(name, id);
                }
                ComponentKind::Element => {
                    let id = self.reserve_element(name.clone(), &definition.node);
                    let scope = self.scope_of(space, &name, &definition);
                    let source = Source { node: definition.node, scope, name: Some(name.clone()) };
                    self.element_progress.insert(id, Progress::Waiting(source));
                    self.schema.element_names.insert(name, id);
                }
                ComponentKind::Attribute => {
                    let id = AttributeId(self.schema.attributes.len() as u32);
                    self.schema.attributes.push(AttributeDecl {
                        name: name.clone(),
                        ty: crate::model::ANY_SIMPLE_TYPE,
                        value: None,
                        inheritable: false,
                    });
                    let scope = self.scope_of(space, &name, &definition);
                    let source = Source { node: definition.node, scope, name: Some(name.clone()) };
                    self.attribute_progress.insert(id, Progress::Waiting(source));
                    self.schema.attribute_names.insert(name, id);
                }
                ComponentKind::Notation => {
                    self.schema.notations.insert(name);
                }
                ComponentKind::Group | ComponentKind::AttributeGroup => {}
            }
        }
    }

    fn reserve_element(&mut self, name: QName, node: &Node) -> ElementId {
        let id = ElementId(self.schema.elements.len() as u32);
        self.schema.elements.push(ElementDecl {
            name,
            ty: ANY_TYPE,
            nillable: false,
            is_abstract: false,
            value: None,
            block: Derivations::NONE,
            final_set: Derivations::NONE,
            heads: Vec::new(),
            constraints: Vec::new(),
            alternatives: Vec::new(),
        });
        self.element_nodes.insert(id, node.clone());
        id
    }

    fn build_global(&mut self, space: ComponentKind, name: &QName) -> Result<()> {
        match space {
            ComponentKind::Type => match self.schema.type_names.get(name).copied() {
                Some(id) => self.finish_type(id),
                None => Ok(()),
            },
            ComponentKind::Element => match self.schema.element_names.get(name).copied() {
                Some(id) => self.finish_element(id),
                None => Ok(()),
            },
            ComponentKind::Attribute => match self.schema.attribute_names.get(name).copied() {
                Some(id) => self.finish_attribute(id),
                None => Ok(()),
            },
            ComponentKind::Group => self.group(name).map(|_| ()),
            ComponentKind::AttributeGroup => self.attribute_group(name),
            ComponentKind::Notation => {
                // §3.14.1: one of the identifiers is required.
                match self.loader.definitions.get(&(space, name.clone())).map(|d| &d.node) {
                    Some(n) if n.attribute(None, "public").is_none() && n.attribute(None, "system").is_none() => {
                        let message = "a notation needs a public or a system identifier";
                        Err(schema_error("n-props-correct.1", message, n))
                    }
                    _ => Ok(()),
                }
            }
        }
    }

    /// Builds the queued anonymous types, and those they contain.
    fn drain(&mut self) -> Result<()> {
        while let Some(id) = self.queue.pop() {
            self.finish_type(id)?;
        }
        Ok(())
    }

    fn check_stack(&self) -> Result<()> {
        if self.guard.exhausted() {
            Err(Error::limit_of(nimloth_xdm::LimitKind::Depth, "schema definitions are nested too deeply"))
        } else {
            Ok(())
        }
    }

    /// Builds the type `id` unless that was done before.
    fn finish_type(&mut self, id: TypeId) -> Result<()> {
        self.check_stack()?;
        self.budget().spend(1)?;
        let Some(progress) = self.types.get_mut(id.index()) else { return Ok(()) };
        match std::mem::replace(progress, Progress::Active) {
            Progress::Done => {
                *progress = Progress::Done;
                Ok(())
            }
            Progress::Active => {
                let node = self.type_nodes.get(&id).cloned();
                Err(match node {
                    Some(node) => circular_type(&node),
                    None => Error::limit("circular type definition"),
                })
            }
            Progress::Waiting(source) => {
                let def = if crate::syntax::is_schema_element(&source.node, "simpleType") {
                    self.simple_type(&source)?
                } else {
                    self.complex_type(&source)?
                };
                self.schema.types[id.index()] = def;
                self.types[id.index()] = Progress::Done;
                Ok(())
            }
        }
    }

    fn is_simple(&self, id: TypeId) -> bool {
        matches!(self.schema.type_def(id).kind, TypeKind::Simple(_))
    }

    fn xdm(&self, id: TypeId) -> Arc<SchemaType> {
        Arc::clone(&self.schema.type_def(id).xdm)
    }

    fn namespace(&self, scope: &Scope) -> Option<&str> {
        self.loader.documents.get(scope.document).and_then(|d| d.namespace.as_deref())
    }

    /// Resolves a QName written in a schema document that refers to a component (§3.17.6.2).
    fn qname(&self, scope: &Scope, node: &Node, text: &str) -> Result<QName> {
        let name = self.name_in(scope, node, text)?;
        let uri = name.namespace().map(str::to_owned);
        let document = self.loader.documents.get(scope.document);
        let known = uri.as_deref() == Some(namespaces::XSI) || document.is_none_or(|d| d.visible.contains(&uri));
        if !known {
            let shown = uri.unwrap_or_else(|| "(no namespace)".to_owned());
            let message = format!("'{text}': the namespace {shown} is not imported");
            return Err(schema_error("src-resolve.4", message, node));
        }
        Ok(name)
    }

    /// The name that a QName in a schema document stands for, whether there is a component or not.
    fn name_in(&self, scope: &Scope, node: &Node, text: &str) -> Result<QName> {
        let document = self.loader.documents.get(scope.document);
        let (prefix, local) = text.split_once(':').map_or((None, text), |(p, l)| (Some(p), l));
        let mut uri = node.lookup_namespace(prefix);
        if uri.is_none() {
            if let Some(prefix) = prefix {
                return Err(schema_error("src-resolve", format!("undeclared namespace prefix '{prefix}'"), node));
            }
            if let Some(d) = document.filter(|d| d.chameleon) {
                uri.clone_from(&d.namespace);
            }
        }
        Ok(QName::with_prefix(prefix, uri.as_deref(), local))
    }

    fn not_found(&self, what: &str, name: &QName, node: &Node) -> Error {
        let mut message = format!("the {what} {} is not defined", name.readable());
        if let Some(facet) = self.left_out.get(name).filter(|_| what == "type") {
            message.push_str(&format!(", as its facet {facet} is not known"));
        } else if !self.loader.unresolved.is_empty() {
            let unresolved = &self.loader.unresolved;
            let shown = unresolved.get(..unresolved.len().min(5)).unwrap_or_default().join(", ");
            let more = if unresolved.len() > 5 { ", ..." } else { "" };
            message.push_str(&format!(" (could not load: {shown}{more})"));
        }
        schema_error("src-resolve", message, node)
    }

    /// The type a QName refers to; it may not be built yet.
    fn type_reference(&self, scope: &Scope, node: &Node, text: &str) -> Result<TypeId> {
        let name = self.qname(scope, node, text)?;
        if let Some(r) = scope.redefinition.as_ref().filter(|r| r.space == ComponentKind::Type && r.name == name) {
            if let Some(id) = r.type_id {
                return Ok(id);
            }
        }
        self.schema.type_names.get(&name).copied().ok_or_else(|| self.not_found("type", &name, node))
    }

    /// A reference to a simple type, which is built if necessary.
    fn simple_reference(&mut self, scope: &Scope, node: &Node, text: &str) -> Result<TypeId> {
        let id = self.type_reference(scope, node, text)?;
        // Building a complex type here could run into a cycle that is none.
        let is_complex = match self.types.get(id.index()) {
            Some(Progress::Waiting(s)) => !crate::syntax::is_schema_element(&s.node, "simpleType"),
            Some(Progress::Active) => {
                self.type_nodes.get(&id).is_some_and(|n| crate::syntax::local(n) == "complexType")
            }
            _ => !self.is_simple(id),
        };
        if is_complex {
            return Err(schema_error("src-resolve", format!("{text} is not a simple type"), node));
        }
        self.finish_type(id)?;
        Ok(id)
    }

    fn anonymous_simple_type(&mut self, node: &Node, scope: &Scope) -> Result<TypeId> {
        let id = self.reserve_type(Source { node: node.clone(), scope: scope.clone(), name: None });
        self.finish_type(id)?;
        Ok(id)
    }

    /// The value of an `xpathDefaultNamespace` attribute in effect.
    fn xpath_default(&self, scope: &Scope, node: &Node) -> Option<String> {
        use crate::loader::token;
        let root = self.loader.documents.get(scope.document).map(|d| &d.root);
        let value = token(node, "xpathDefaultNamespace")
            .or_else(|| root.and_then(|r| token(r, "xpathDefaultNamespace")))
            .unwrap_or_else(|| "##local".to_owned());
        match value.as_str() {
            "##local" => None,
            "##defaultNamespace" => node.lookup_namespace(None),
            "##targetNamespace" => self.namespace(scope).map(str::to_owned),
            uri => Some(uri.to_owned()),
        }
    }

    /// Compiles the `test` attribute of an assertion or alternative.
    fn test(&self, scope: &Scope, node: &Node, has_value: bool) -> Result<Option<Arc<crate::assertion::Assertion>>> {
        let Some(test) = crate::loader::attribute(node, "test") else { return Ok(None) };
        let default = self.xpath_default(scope, node);
        crate::assertion::Assertion::compile(&test, node, default.as_deref(), has_value, self.budget())
            .map(|a| Some(Arc::new(a)))
            .map_err(|e| match e.category() {
                ErrorCategory::Limit => e,
                _ => schema_error("xpath-valid", crate::assertion::invalid_test(&test, &e), node),
            })
    }

    /// The global declaration that directly contains an anonymous type.
    fn owner(&self, source: &Source) -> Option<TypeOwner> {
        let declaration = source.node.parent().filter(|_| source.name.is_none())?;
        let is_global = declaration.parent().is_some_and(|p| matches!(local(&p).as_str(), "schema" | "override"));
        let name = token(&declaration, "name").filter(|_| is_global)?;
        let name = QName::new(self.namespace(&source.scope), &name);
        match local(&declaration).as_str() {
            "element" => Some(TypeOwner::Element(name)),
            "attribute" => Some(TypeOwner::Attribute(name)),
            _ => None,
        }
    }

    /// The type as the data model sees it.
    fn complex_xdm(&self, source: &Source, base: TypeId, content: &ContentType, asserted: bool) -> Arc<SchemaType> {
        let content = match content {
            ContentType::Empty => Content::Empty,
            ContentType::Simple(id) => Content::Simple(self.xdm(*id)),
            ContentType::Complex { mixed: true, .. } => Content::Mixed,
            ContentType::Complex { .. } => Content::ElementOnly,
        };
        Arc::new(SchemaType {
            name: source.name.clone(),
            base: Some(self.xdm(base)),
            variety: Variety::Complex(content),
            restricted_union: false,
            simple: None,
            owner: self.owner(source),
            asserted,
        })
    }

    fn add_constraint(&mut self, constraint: Constraint) -> ConstraintId {
        let id = ConstraintId(self.schema.constraints.len() as u32);
        self.schema.constraints.push(constraint);
        id
    }
}
