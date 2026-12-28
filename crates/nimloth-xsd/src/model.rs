//! Schema components (XSD 1.1 Part 1 §2.2, §3).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use nimloth_xdm::schema::{AttributeDeclaration, ElementDeclaration};
use nimloth_xdm::{AtomicValue, Document, QName, Result, SchemaComponents, SchemaType};

use crate::assertion::Assertion;
use crate::content::Model;
use crate::facets::{Facets, values_key};
use crate::identity::Constraint;
use crate::validate::{self, ValidationOptions};
use crate::wildcard::Wildcard;
use crate::{Schema, functions_document};

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub(crate) struct $name(pub u32);
        impl $name {
            pub(crate) fn index(self) -> usize {
                self.0 as usize
            }
        }
    )*};
}

ids! {
    /// Index of a type definition.
    TypeId,
    /// Index of an element declaration.
    ElementId,
    /// Index of an attribute declaration.
    AttributeId,
    /// Index of an identity constraint.
    ConstraintId
}

/// A set of derivation methods (`block`, `final`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Derivations(u8);

impl Derivations {
    pub(crate) const NONE: Derivations = Derivations(0);
    pub(crate) const EXTENSION: Derivations = Derivations(1);
    pub(crate) const RESTRICTION: Derivations = Derivations(2);
    pub(crate) const SUBSTITUTION: Derivations = Derivations(4);
    pub(crate) const LIST: Derivations = Derivations(8);
    pub(crate) const UNION: Derivations = Derivations(16);

    pub(crate) fn contains(self, other: Derivations) -> bool {
        self.0 & other.0 != 0
    }

    pub(crate) const fn union(self, other: Derivations) -> Derivations {
        Derivations(self.0 | other.0)
    }

    pub(crate) fn intersect(self, other: Derivations) -> Derivations {
        Derivations(self.0 & other.0)
    }

    /// Whether every method of `other` is in this set.
    pub(crate) fn includes(self, other: Derivations) -> bool {
        self.0 & other.0 == other.0
    }
}

/// A default or fixed value.
#[derive(Clone)]
pub(crate) struct ValueConstraint {
    pub fixed: bool,
    /// The lexical form, after whitespace normalization by the type.
    pub text: String,
    /// What it was before, if another member of a union would accept the normalized text.
    pub source: Option<String>,
    /// Key of the typed value.
    pub key: String,
    /// The QNames in the value.
    pub names: Vec<ValueName>,
}

/// A QName in a default value.
#[derive(Clone)]
pub(crate) struct ValueName {
    /// The item of the list that it is, or 0.
    pub index: usize,
    pub prefix: Option<String>,
    /// Empty for none.
    pub namespace: String,
}

impl ValueConstraint {
    /// Whether `values` is the constrained value.
    pub(crate) fn equals(&self, values: &[AtomicValue]) -> bool {
        self.key == values_key(values)
    }
}

/// A type alternative (§3.12): the type applies if the test is true (or
/// there is none).
#[derive(Clone)]
pub(crate) struct Alternative {
    pub test: Option<Arc<Assertion>>,
    pub ty: TypeId,
}

pub(crate) struct ElementDecl {
    pub name: QName,
    pub ty: TypeId,
    pub nillable: bool,
    pub is_abstract: bool,
    pub value: Option<ValueConstraint>,
    pub block: Derivations,
    pub final_set: Derivations,
    /// The heads of the substitution groups the element belongs to.
    pub heads: Vec<ElementId>,
    pub constraints: Vec<ConstraintId>,
    pub alternatives: Vec<Alternative>,
}

pub(crate) struct AttributeDecl {
    pub name: QName,
    pub ty: TypeId,
    pub value: Option<ValueConstraint>,
    pub inheritable: bool,
}

/// An attribute declaration in a complex type.
#[derive(Clone)]
pub(crate) struct AttributeUse {
    pub decl: AttributeId,
    pub required: bool,
    /// The use's own constraint, or the declaration's.
    pub value: Option<ValueConstraint>,
    pub inheritable: bool,
    /// Identifies the component: the same use reached through several
    /// attribute groups is one use.
    pub serial: u32,
}

/// A particle: a term and how often it may occur.
#[derive(Clone, Debug)]
pub(crate) struct Particle {
    pub min: u32,
    pub max: Option<u32>,
    pub term: Term,
}

#[derive(Clone, Debug)]
pub(crate) enum Term {
    Element(ElementId),
    Wildcard(Arc<Wildcard>),
    Sequence(Arc<Vec<Particle>>),
    Choice(Arc<Vec<Particle>>),
    All(Arc<Vec<Particle>>),
}

impl Particle {
    pub(crate) fn once(term: Term) -> Self {
        Particle { min: 1, max: Some(1), term }
    }

    pub(crate) fn empty_sequence() -> Self {
        Particle::once(Term::Sequence(Arc::new(Vec::new())))
    }

    /// The number of parts, counting every use of a shared group, or a
    /// larger number than `limit` if there are more.
    pub(crate) fn size_within(&self, limit: usize) -> usize {
        let mut pending = vec![self];
        let mut seen = 0usize;
        while let Some(p) = pending.pop() {
            seen += 1;
            match &p.term {
                Term::Element(_) | Term::Wildcard(_) => {}
                Term::Sequence(items) | Term::All(items) | Term::Choice(items) => {
                    if seen + pending.len() + items.len() > limit {
                        return limit.saturating_add(1);
                    }
                    pending.extend(items.iter());
                }
            }
        }
        seen
    }

    /// Whether the particle matches the empty sequence (§3.9.6.3).
    pub(crate) fn is_emptiable(&self) -> bool {
        self.min == 0
            || match &self.term {
                Term::Element(_) | Term::Wildcard(_) => false,
                Term::Sequence(items) | Term::All(items) => items.iter().all(Particle::is_emptiable),
                Term::Choice(items) => items.iter().any(Particle::is_emptiable),
            }
    }

    /// Calls `visit` for every element and wildcard term.
    pub(crate) fn visit_terms(&self, visit: &mut dyn FnMut(&Particle)) {
        match &self.term {
            Term::Element(_) | Term::Wildcard(_) => visit(self),
            Term::Sequence(items) | Term::All(items) | Term::Choice(items) => {
                items.iter().for_each(|p| p.visit_terms(visit));
            }
        }
    }
}

/// Open content (§3.4.2.3): elements allowed beside the content model.
#[derive(Clone, Debug)]
pub(crate) struct OpenContent {
    /// Only after the content matched by the particle.
    pub suffix: bool,
    pub wildcard: Arc<Wildcard>,
}

#[derive(Clone)]
pub(crate) enum ContentType {
    Empty,
    Simple(TypeId),
    Complex { mixed: bool, particle: Particle, open: Option<OpenContent> },
}

pub(crate) struct SimpleDef {
    pub final_set: Derivations,
    /// How the type was derived: restriction, list or union.
    pub method: Derivations,
    pub facets: Arc<Facets>,
}

pub(crate) struct ComplexDef {
    pub is_abstract: bool,
    pub block: Derivations,
    pub final_set: Derivations,
    /// Extension or restriction.
    pub method: Derivations,
    pub content: ContentType,
    pub attributes: Vec<AttributeUse>,
    pub wildcard: Option<Wildcard>,
    /// Inherited assertions first.
    pub assertions: Vec<Arc<Assertion>>,
    /// The compiled content model (complex content only).
    pub model: Option<Model>,
    /// Element declarations in the content model, by name.
    pub local_elements: HashMap<QName, ElementId>,
}

pub(crate) enum TypeKind {
    Simple(SimpleDef),
    Complex(Box<ComplexDef>),
}

pub(crate) struct TypeDef {
    /// The type as the data model sees it.
    pub xdm: Arc<SchemaType>,
    pub base: Option<TypeId>,
    pub kind: TypeKind,
}

impl TypeDef {
    pub(crate) fn complex(&self) -> Option<&ComplexDef> {
        match &self.kind {
            TypeKind::Complex(c) => Some(c),
            TypeKind::Simple(_) => None,
        }
    }

    /// The method of the last derivation step.
    pub(crate) fn method(&self) -> Derivations {
        match &self.kind {
            TypeKind::Complex(c) => c.method,
            TypeKind::Simple(s) => s.method,
        }
    }
}

/// The type `xs:anyType` is always the first one.
pub(crate) const ANY_TYPE: TypeId = TypeId(0);
/// `xs:anySimpleType`
pub(crate) const ANY_SIMPLE_TYPE: TypeId = TypeId(1);

/// All components of a schema.
#[derive(Default)]
pub(crate) struct Components {
    pub types: Vec<TypeDef>,
    pub elements: Vec<ElementDecl>,
    pub attributes: Vec<AttributeDecl>,
    pub constraints: Vec<Constraint>,
    pub type_names: HashMap<QName, TypeId>,
    pub element_names: HashMap<QName, ElementId>,
    pub attribute_names: HashMap<QName, AttributeId>,
    pub notations: HashSet<QName>,
    /// The members of each substitution group, transitively and without the
    /// members blocked by the head, by head.
    pub substitutes: HashMap<ElementId, Vec<ElementId>>,
    /// The names of each of these groups, with the head.
    pub substitute_names: HashMap<ElementId, Arc<HashMap<QName, ElementId>>>,
    pub element_declarations: HashMap<QName, Arc<ElementDeclaration>>,
    pub attribute_declarations: HashMap<QName, Arc<AttributeDeclaration>>,
}

impl Components {
    pub(crate) fn type_def(&self, id: TypeId) -> &TypeDef {
        &self.types[id.index()]
    }

    pub(crate) fn element(&self, id: ElementId) -> &ElementDecl {
        &self.elements[id.index()]
    }

    pub(crate) fn attribute(&self, id: AttributeId) -> &AttributeDecl {
        &self.attributes[id.index()]
    }

    /// Whether the (content) type is `xs:anySimpleType` or
    /// `xs:anyAtomicType`, which do not say which value a text stands for
    /// (§2.2.1.2).
    pub(crate) fn has_unspecified_values(&self, id: TypeId) -> bool {
        use nimloth_xdm::schema::Variety;
        let simple = match &self.type_def(id).kind {
            TypeKind::Simple(_) => id,
            TypeKind::Complex(c) => match c.content {
                ContentType::Simple(id) => id,
                _ => return false,
            },
        };
        matches!(
            self.type_def(simple).xdm.variety,
            Variety::AnySimple | Variety::Atomic(nimloth_xdm::AtomicType::AnyAtomic)
        )
    }

    /// The element itself and the elements that may be substituted for it.
    pub(crate) fn substitution_group(&self, id: ElementId) -> Vec<ElementId> {
        let mut out = vec![id];
        if let Some(members) = self.substitutes.get(&id) {
            out.extend(members.iter().copied());
        }
        out
    }

    /// The names of the element and of the elements that may be substituted
    /// for it.
    pub(crate) fn names_of(&self, id: ElementId) -> Arc<HashMap<QName, ElementId>> {
        match self.substitute_names.get(&id) {
            Some(names) => Arc::clone(names),
            None => Arc::new(HashMap::from([(self.element(id).name.clone(), id)])),
        }
    }

    /// Type Derivation OK (§3.4.6.5 and §3.16.6.3): whether `derived` is
    /// `base` or derived from it without any of the `blocked` methods.
    pub(crate) fn derives(&self, derived: TypeId, base: TypeId, blocked: Derivations) -> bool {
        // A simple type is also derived from a union by being one of its
        // members, directly or through other unions, if those have no facets.
        // That counts as restriction as well (§3.16.6.3 clause 2.1).
        let is_blocked = derived != base && blocked.contains(Derivations::RESTRICTION);
        let members = if is_blocked { Default::default() } else { self.pure_union_members(base) };
        let mut current = derived;
        loop {
            if current == base {
                return true;
            }
            let def = self.type_def(current);
            if matches!(def.kind, TypeKind::Simple(_)) && members.contains(&Arc::as_ptr(&def.xdm)) {
                return true;
            }
            let Some(next) = def.base else { return false };
            // Lists and unions derive from xs:anySimpleType, which counts
            // as restriction here (§3.16.6.3 clause 2.2.2).
            let method = match def.kind {
                TypeKind::Simple(_) => Derivations::RESTRICTION,
                TypeKind::Complex(_) => def.method(),
            };
            if blocked.contains(method) {
                return false;
            }
            current = next;
        }
    }

    /// Validly substitutable (§3.3.4.2): whether `derived` can stand for
    /// `base`, subject to the `blocked` methods.
    pub(crate) fn substitutable(&self, derived: TypeId, base: TypeId, blocked: Derivations) -> bool {
        let blocked = match (self.type_def(derived).complex(), self.type_def(base).complex()) {
            (Some(_), Some(b)) => blocked.union(b.block),
            _ => blocked,
        };
        self.derives(derived, base, blocked)
    }

    /// The locally declared type of the element `name` (§3.4.4.1).
    pub(crate) fn locally_declared(&self, ty: TypeId, name: &QName) -> Option<TypeId> {
        self.locally_declared_within(ty, name).0
    }

    /// The same, with the number of types that were looked at.
    pub(crate) fn locally_declared_within(&self, ty: TypeId, name: &QName) -> (Option<TypeId>, usize) {
        let mut visited = 0;
        let mut current = Some(ty).filter(|t| *t != ANY_TYPE);
        while let Some(id) = current {
            visited += 1;
            let def = self.type_def(id);
            let Some(complex) = def.complex() else { break };
            if let Some(e) = complex.local_elements.get(name) {
                return (Some(self.element(*e).ty), visited);
            }
            current = def.base.filter(|b| *b != ANY_TYPE);
        }
        (None, visited)
    }

    /// The locally declared type of the attribute `name` (§3.4.4.1).
    pub(crate) fn locally_declared_attribute(&self, ty: TypeId, name: &QName) -> Option<TypeId> {
        let mut current = Some(ty).filter(|t| *t != ANY_TYPE);
        while let Some(id) = current {
            let def = self.type_def(id);
            if let Some(u) = def.complex()?.attributes.iter().find(|u| self.attribute(u.decl).name == *name) {
                return Some(self.attribute(u.decl).ty);
            }
            current = def.base.filter(|b| *b != ANY_TYPE);
        }
        None
    }

    /// The transitive members of a union type without facets.
    fn pure_union_members(&self, id: TypeId) -> HashSet<*const SchemaType> {
        let mut out = HashSet::new();
        let mut pending = vec![&self.type_def(id).xdm];
        while let Some(ty) = pending.pop() {
            if let nimloth_xdm::schema::Variety::Union(members) = &ty.variety {
                if !ty.restricted_union {
                    pending.extend(members.iter().filter(|m| out.insert(Arc::as_ptr(m))));
                }
            }
        }
        out
    }

    pub(crate) fn is_global_element(&self, name: &QName) -> bool {
        self.element_names.contains_key(name)
    }

    pub(crate) fn is_global_attribute(&self, name: &QName) -> bool {
        self.attribute_names.contains_key(name)
    }
}

impl SchemaComponents for Components {
    fn type_definition(&self, name: &QName) -> Option<Arc<SchemaType>> {
        self.type_names.get(name).map(|id| Arc::clone(&self.type_def(*id).xdm))
    }

    fn element_declaration(&self, name: &QName) -> Option<Arc<ElementDeclaration>> {
        self.element_declarations.get(name).cloned()
    }

    fn attribute_declaration(&self, name: &QName) -> Option<Arc<AttributeDeclaration>> {
        self.attribute_declarations.get(name).cloned()
    }

    fn validate_function_result(&self, result: &Document) -> Result<Document> {
        let options = ValidationOptions::default();
        let root = result.root().children().next().and_then(|n| n.name().cloned());
        // The expression may refer to these types if the schema imports them.
        if root.is_some_and(|name| self.element_names.contains_key(&name)) {
            return validate::validate(self, result, &options)?.into_document();
        }
        static FUNCTIONS: OnceLock<Result<Schema>> = OnceLock::new();
        let schema = FUNCTIONS.get_or_init(|| Schema::builder().schema(&functions_document()?).build());
        schema.as_ref().map_err(Clone::clone)?.validate(result)
    }
}
