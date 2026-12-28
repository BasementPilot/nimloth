//! Element and attribute declarations, groups, wildcards and identity
//! constraints (XSD 1.1 Part 1 §3.2, §3.3, §3.5–§3.8, §3.10, §3.11).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use nimloth_xdm::chars::collapse_whitespace;
use nimloth_xdm::schema::{ParsedText, ValueContext};
use nimloth_xdm::{
    AtomicType, AtomicValue, Error, ErrorCategory, Node, NodeKind, QName, Result, SchemaType, WorkBudget, namespaces,
};

use super::simple::count;
use super::{
    AttributeParts, AttributeSet, Builder, PendingConstraint, PendingReference, PendingValue, Progress, Scope, Source,
    xs,
};
use crate::facets::{Facet, WhiteSpace, values_key};
use crate::identity::{self, Constraint, ConstraintKind};
use crate::loader::{ComponentKind, Definition, attribute, derivations, token};
use crate::model::{
    ANY_SIMPLE_TYPE, ANY_TYPE, Alternative, AttributeDecl, AttributeId, AttributeUse, Derivations, ElementId, Particle,
    Term, TypeId, ValueConstraint, ValueName,
};
use crate::syntax::{is_schema_element, local, schema_children, schema_error};
use crate::wildcard::{Intersection, Namespace, NamespaceSet, Process, Wildcard};

/// `{extension, restriction}`
pub(super) const DERIVED: Derivations = Derivations::EXTENSION.union(Derivations::RESTRICTION);

pub(super) fn is_true(node: &Node, name: &str) -> bool {
    matches!(token(node, name).as_deref(), Some("true" | "1"))
}

fn is_type(node: &Node) -> bool {
    matches!(local(node).as_str(), "simpleType" | "complexType")
}

/// A chain of attribute groups is followed from each of them.
const GROUPS_PER_STEP: usize = 8;
/// The same for names that a wildcard excludes.
const NAMES_PER_STEP: usize = 64;

/// Splits an attribute value that is a list.
fn words(text: &str) -> Vec<String> {
    collapse_whitespace(text).split(' ').filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// `minOccurs` and `maxOccurs`; `None` if the particle does not exist.
fn occurs(node: &Node) -> Result<Option<(u32, Option<u32>)>> {
    let clamp = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    let min = token(node, "minOccurs").map_or(1, |v| count(&v));
    let max = match token(node, "maxOccurs").as_deref() {
        Some("unbounded") => None,
        Some(v) => Some(count(v)),
        None => Some(1),
    };
    if max.is_some_and(|max| min > max) {
        return Err(schema_error("p-props-correct.2.1", "minOccurs is greater than maxOccurs", node));
    }
    Ok(if max == Some(0) { None } else { Some((clamp(min), max.map(clamp))) })
}

/// The largest size of a model group, with the groups it refers to.
const MAX_PARTICLES: usize = 100_000;

impl Builder<'_> {
    /// The default or fixed value `text` for the simple type `ty`.
    pub(super) fn value_constraint(
        &self,
        rule: &str,
        node: &Node,
        ty: &Arc<SchemaType>,
        fixed: bool,
        text: &str,
    ) -> Result<ValueConstraint> {
        let resolve = |p: Option<&str>| node.lookup_namespace(p);
        let parsed = self.with_value(|budget| {
            let context = ValueContext::new(&resolve, budget);
            let parsed = ty.parse_whole(text, &context)?;
            let is_same = ty.accepts_again(text, &parsed, &context)?;
            Ok((parsed, (!is_same).then(|| text.to_owned())))
        })?;
        let (ParsedText { values, text, .. }, source) = parsed.map_err(|e| {
            if e.category() == ErrorCategory::Limit {
                return Error::limit(e.message());
            }
            schema_error(
                rule,
                format!("the {} value is not valid: {}", if fixed { "fixed" } else { "default" }, e.message()),
                node,
            )
        })?;
        let names = values.iter().enumerate().filter_map(|(index, v)| match v.plain() {
            AtomicValue::QName(q) | AtomicValue::Notation(q) => Some(ValueName {
                index,
                prefix: q.prefix().map(str::to_owned),
                namespace: q.namespace().unwrap_or_default().to_owned(),
            }),
            _ => None,
        });
        let names = names.collect();
        Ok(ValueConstraint { fixed, text, source, key: values_key(&values), names })
    }

    /// The `default` or `fixed` attribute.
    fn value_attribute(&self, rule: &str, node: &Node) -> Result<Option<(bool, String)>> {
        match (attribute(node, "default"), attribute(node, "fixed")) {
            (Some(_), Some(_)) => Err(schema_error(rule, "default and fixed cannot both be given", node)),
            (Some(d), None) => Ok(Some((false, d))),
            (None, Some(f)) => Ok(Some((true, f))),
            (None, None) => Ok(None),
        }
    }

    /// The name of a local element or attribute declaration.
    fn local_name(&self, rule: &str, node: &Node, scope: &Scope, is_element: bool) -> Result<QName> {
        let name = token(node, "name").unwrap_or_default();
        let own = self.namespace(scope);
        if let Some(target) = attribute(node, "targetNamespace") {
            if node.attribute(None, "form").is_some() {
                return Err(schema_error(rule, "targetNamespace and form cannot both be given", node));
            }
            let target = (!target.is_empty()).then_some(target);
            if target.as_deref() != own && !in_restriction(node) {
                let message = "a foreign targetNamespace is only allowed within a restriction";
                return Err(schema_error(rule, message, node));
            }
            return Ok(QName::new(target.as_deref(), &name));
        }
        let document = self.loader.documents.get(scope.document);
        let qualified = match token(node, "form") {
            Some(form) => form == "qualified",
            None => document.is_some_and(|d| if is_element { d.elements_qualified } else { d.attributes_qualified }),
        };
        Ok(QName::new(own.filter(|_| qualified), &name))
    }

    // Elements ------------------------------------------------------------

    pub(super) fn finish_element(&mut self, id: ElementId) -> Result<()> {
        self.check_stack()?;
        match self.element_progress.insert(id, Progress::Active) {
            None | Some(Progress::Done) => {}
            Some(Progress::Active) => {
                let node = self.element_nodes.get(&id).cloned();
                let message = "the element belongs to its own substitution group";
                return Err(node.map_or_else(
                    || nimloth_xdm::Error::limit(message),
                    |n| schema_error("e-props-correct.5", message, &n),
                ));
            }
            Some(Progress::Waiting(source)) => self.element_declaration(id, &source.node, &source.scope)?,
        }
        self.element_progress.insert(id, Progress::Done);
        Ok(())
    }

    fn element_declaration(&mut self, id: ElementId, node: &Node, scope: &Scope) -> Result<()> {
        let children = schema_children(node);
        let value = self.value_attribute("src-element.1", node)?;
        let mut heads = Vec::new();
        for head in words(&attribute(node, "substitutionGroup").unwrap_or_default()) {
            let name = self.qname(scope, node, &head)?;
            let Some(head) = self.schema.element_names.get(&name).copied() else {
                return Err(self.not_found("element", &name, node));
            };
            self.finish_element(head)?;
            heads.push(head);
        }
        let inline = children.first().filter(|c| is_type(c));
        let ty = match (token(node, "type"), inline) {
            (Some(_), Some(_)) => {
                return Err(schema_error("src-element.3", "a type attribute and an inline type are both given", node));
            }
            (Some(name), None) => self.type_reference(scope, node, &name)?,
            (None, Some(inline)) => self.anonymous_type(inline, scope),
            (None, None) => heads.first().map_or(ANY_TYPE, |h| self.schema.element(*h).ty),
        };
        let document = self.loader.documents.get(scope.document);
        let block = match token(node, "block") {
            Some(text) => derivations(&text, DERIVED.union(Derivations::SUBSTITUTION)),
            None => document.map_or(Derivations::NONE, |d| d.block_default),
        };
        let final_set = match token(node, "final") {
            Some(text) => derivations(&text, DERIVED),
            None => document.map_or(Derivations::NONE, |d| d.final_default.intersect(DERIVED)),
        };
        let alternatives = self.alternatives(&children, scope)?;
        let mut constraints = Vec::new();
        for child in &children {
            let kind = local(child);
            if !matches!(kind.as_str(), "unique" | "key" | "keyref") {
                continue;
            }
            match (token(child, "name"), token(child, "ref")) {
                (Some(name), None) => constraints.push(self.identity_constraint(child, scope, &name)?),
                (None, Some(reference)) => {
                    if !schema_children(child).is_empty() || child.attribute(None, "refer").is_some() {
                        let message = "a reference to an identity constraint cannot define one";
                        return Err(schema_error("src-identity-constraint.4", message, child));
                    }
                    let name = self.qname(scope, child, &reference)?;
                    self.constraint_references.push(PendingConstraint { element: id, name, kind, node: child.clone() });
                }
                _ => {
                    let message = "an identity constraint needs either a name or a ref attribute";
                    return Err(schema_error("src-identity-constraint.1", message, child));
                }
            }
        }
        if let Some((fixed, text)) = value {
            self.values.push(PendingValue { element: id, fixed, text, node: node.clone() });
        }
        let decl = &mut self.schema.elements[id.index()];
        decl.ty = ty;
        decl.nillable = is_true(node, "nillable");
        decl.is_abstract = is_true(node, "abstract");
        decl.block = block;
        decl.final_set = final_set;
        decl.heads = heads;
        decl.constraints = constraints;
        decl.alternatives = alternatives;
        Ok(())
    }

    /// The type table (§3.3.2.1, §3.12.2).
    fn alternatives(&mut self, children: &[Node], scope: &Scope) -> Result<Vec<Alternative>> {
        let nodes: Vec<&Node> = children.iter().filter(|c| local(c) == "alternative").collect();
        let mut out = Vec::new();
        for (i, node) in nodes.iter().enumerate() {
            let test = self.test(scope, node, false)?;
            if test.is_none() && i + 1 != nodes.len() {
                return Err(schema_error("src-element.5", "only the last alternative can omit the test", node));
            }
            let inline = schema_children(node).into_iter().next();
            let ty = match (token(node, "type"), inline) {
                (Some(name), None) => self.type_reference(scope, node, &name)?,
                (None, Some(inline)) => self.anonymous_type(&inline, scope),
                _ => {
                    let message = "an alternative needs either a type attribute or an inline type";
                    return Err(schema_error("src-type-alternative", message, node));
                }
            };
            out.push(Alternative { test, ty });
        }
        Ok(out)
    }

    fn identity_constraint(&mut self, node: &Node, scope: &Scope, name: &str) -> Result<crate::model::ConstraintId> {
        let children = schema_children(node);
        let Some((selector, fields)) = children.split_first() else {
            return Err(schema_error("src-identity-constraint.2", "the selector is missing", node));
        };
        let parse = |n: &Node, field: bool| {
            let text = attribute(n, "xpath").unwrap_or_default();
            let default = self.xpath_default(scope, n);
            identity::parse(&text, field, &|p| n.lookup_namespace(Some(p)), default.as_deref()).map_err(|e| {
                let rule = if field { "c-fields-xpaths" } else { "c-selector-xpath" };
                schema_error(rule, format!("'{text}' is not a valid path: {e}"), n)
            })
        };
        let selector = parse(selector, false)?;
        let fields = fields.iter().map(|f| parse(f, true)).collect::<Result<Vec<_>>>()?;
        let name = QName::new(self.namespace(scope), name);
        let kind = match local(node).as_str() {
            "key" => ConstraintKind::Key,
            // Resolved when all constraints are known.
            "keyref" => ConstraintKind::Keyref(crate::model::ConstraintId(u32::MAX)),
            _ => ConstraintKind::Unique,
        };
        let id = self.add_constraint(Constraint { name: name.clone(), kind, selector, fields });
        if self.constraint_names.insert(name.clone(), id).is_some() {
            let message = format!("the identity constraint {} is defined twice", name.readable());
            return Err(schema_error("sch-props-correct.2", message, node));
        }
        if local(node) == "keyref" {
            let Some(refer) = token(node, "refer") else {
                return Err(schema_error("src-identity-constraint.3", "a keyref needs a refer attribute", node));
            };
            let refer = self.qname(scope, node, &refer)?;
            self.references.push(PendingReference { constraint: id, refer, node: node.clone() });
        }
        Ok(id)
    }

    // Particles -----------------------------------------------------------

    /// The particle for an element, group or wildcard in a content model.
    pub(super) fn particle(&mut self, node: &Node, scope: &Scope) -> Result<Option<Particle>> {
        self.check_stack()?;
        self.budget().spend(1)?;
        let Some((min, max)) = occurs(node)? else { return Ok(None) };
        let term = match local(node).as_str() {
            "element" => self.element_term(node, scope)?,
            "any" => Term::Wildcard(Arc::new(self.wildcard(node, scope, false)?)),
            "group" => {
                let reference = token(node, "ref").unwrap_or_default();
                let name = self.qname(scope, node, &reference)?;
                let previous =
                    scope.redefinition.as_ref().filter(|r| r.space == ComponentKind::Group && r.name == name);
                let particle = if let Some(r) = previous.cloned() {
                    r.used.set(r.used.get() + 1);
                    if (min, max) != (1, Some(1)) {
                        let message = "a redefined group must refer to itself exactly once";
                        return Err(schema_error("src-redefine.6.1.2", message, node));
                    }
                    self.redefined_group(&name, &r.previous)?
                } else {
                    if !self.loader.definitions.contains_key(&(ComponentKind::Group, name.clone())) {
                        return Err(self.not_found("model group", &name, node));
                    }
                    self.group(&name)?
                };
                particle.term
            }
            _ => self.compositor(node, scope)?,
        };
        if matches!(term, Term::All(_)) && max != Some(1) {
            return Err(schema_error("cos-all-limited.1.2", "an all group can occur at most once", node));
        }
        Ok(Some(Particle { min, max, term }))
    }

    /// The model group of an `all`, `choice` or `sequence` element.
    fn compositor(&mut self, node: &Node, scope: &Scope) -> Result<Term> {
        let kind = local(node);
        let mut items = Vec::new();
        for child in schema_children(node) {
            let Some(p) = self.particle(&child, scope)? else { continue };
            match (&p.term, kind.as_str()) {
                (Term::All(inner), "all") => {
                    if p.min != 1 {
                        let message = "a group within an all group must occur exactly once";
                        return Err(schema_error("cos-all-limited.1.3", message, &child));
                    }
                    items.extend(inner.iter().cloned());
                }
                (Term::All(_), _) => {
                    let message = "an all group cannot be part of a sequence or choice";
                    return Err(schema_error("cos-all-limited.1.2", message, &child));
                }
                (Term::Sequence(_) | Term::Choice(_), "all") => {
                    let message = "an all group can only contain other all groups";
                    return Err(schema_error("cos-all-limited.2", message, &child));
                }
                _ => items.push(p),
            }
        }
        let items = Arc::new(items);
        let term = match kind.as_str() {
            "all" => Term::All(items),
            "choice" => Term::Choice(items),
            _ => Term::Sequence(items),
        };
        // Groups that refer to others several times grow exponentially.
        let size = Particle::once(term.clone()).size_within(MAX_PARTICLES);
        self.budget().spend_items(size / 4)?;
        if size > MAX_PARTICLES {
            return Err(nimloth_xdm::Error::limit(format!("a model group has more than {MAX_PARTICLES} particles")));
        }
        Ok(term)
    }

    fn element_term(&mut self, node: &Node, scope: &Scope) -> Result<Term> {
        match (token(node, "ref"), token(node, "name")) {
            (Some(reference), None) => {
                let extra = node.attributes().find(|a| {
                    a.name().is_some_and(|n| {
                        n.namespace().is_none() && !matches!(n.local_name(), "ref" | "minOccurs" | "maxOccurs" | "id")
                    })
                });
                if let Some(extra) = extra {
                    let name = extra.name().map(|n| n.local_name().to_owned()).unwrap_or_default();
                    let message = format!("the attribute {name} cannot be combined with ref");
                    return Err(schema_error("src-element.2.2", message, node));
                }
                if !schema_children(node).is_empty() {
                    let message = "a reference to an element cannot have content";
                    return Err(schema_error("src-element.2.2", message, node));
                }
                let name = self.qname(scope, node, &reference)?;
                let id = self.schema.element_names.get(&name).copied();
                id.map(Term::Element).ok_or_else(|| self.not_found("element", &name, node))
            }
            (None, Some(_)) => {
                let name = self.local_name("src-element.4", node, scope, true)?;
                let id = self.reserve_element(name, node);
                self.element_declaration(id, node, &scope.plain())?;
                Ok(Term::Element(id))
            }
            _ => Err(schema_error("src-element.2.1", "an element needs either a name or a ref attribute", node)),
        }
    }

    /// The model group definition `name` as a particle.
    pub(super) fn group(&mut self, name: &QName) -> Result<Particle> {
        self.check_stack()?;
        let Some(definition) = self.loader.definitions.get(&(ComponentKind::Group, name.clone())).cloned() else {
            return Ok(Particle::empty_sequence());
        };
        match self.groups.get(name) {
            Some(Some(p)) => return Ok(p.clone()),
            Some(None) => {
                let message = format!("the group {} contains itself", name.readable());
                return Err(schema_error("mg-props-correct.2", message, &definition.node));
            }
            None => {}
        }
        self.groups.insert(name.clone(), None);
        let particle = self.redefined_group(name, &definition)?;
        self.groups.insert(name.clone(), Some(particle.clone()));
        Ok(particle)
    }

    /// Reads a group definition and, if it is a redefinition, the ones
    /// before it, which have to satisfy the constraints as well.
    fn redefined_group(&mut self, name: &QName, definition: &Definition) -> Result<Particle> {
        self.check_stack()?;
        let scope = self.scope_of(ComponentKind::Group, name, definition);
        let particle = self.group_definition(&definition.node, &scope)?;
        if let Some(r) = &scope.redefinition {
            match r.used.get() {
                0 => {
                    let previous = self.redefined_group(name, &r.previous)?;
                    self.group_restrictions.push((particle.clone(), previous, definition.node.clone()));
                }
                1 => {}
                _ => {
                    let message = "a redefined group must refer to itself exactly once";
                    return Err(schema_error("src-redefine.6.1.1", message, &definition.node));
                }
            }
        }
        Ok(particle)
    }

    fn group_definition(&mut self, node: &Node, scope: &Scope) -> Result<Particle> {
        match schema_children(node).first() {
            Some(model) => Ok(Particle::once(self.compositor(model, scope)?)),
            None => Ok(Particle::empty_sequence()),
        }
    }

    // Wildcards -----------------------------------------------------------

    pub(super) fn wildcard(&self, node: &Node, scope: &Scope, is_attribute: bool) -> Result<Wildcard> {
        let own: Namespace = self.namespace(scope).map(Arc::from);
        let list = |text: &str| -> Result<BTreeSet<Namespace>> {
            let mut out = BTreeSet::new();
            for word in words(text) {
                out.insert(match word.as_str() {
                    "##targetNamespace" => own.clone(),
                    "##local" => None,
                    w if w.starts_with("##") => {
                        return Err(schema_error("s4s-att-invalid-value", format!("unexpected '{w}'"), node));
                    }
                    uri => Some(Arc::from(uri)),
                });
            }
            Ok(out)
        };
        let namespaces = match (attribute(node, "namespace"), attribute(node, "notNamespace")) {
            (Some(_), Some(_)) => {
                let message = "namespace and notNamespace cannot both be given";
                return Err(schema_error("src-wildcard", message, node));
            }
            (Some(text), None) => match collapse_whitespace(&text).as_str() {
                "##any" => NamespaceSet::Any,
                "##other" => NamespaceSet::Not(BTreeSet::from([None, own.clone()])),
                text => NamespaceSet::Only(list(text)?),
            },
            (None, Some(text)) => {
                let excluded = list(&text)?;
                if excluded.is_empty() {
                    return Err(schema_error("w-props-correct.2", "notNamespace must not be empty", node));
                }
                NamespaceSet::Not(excluded)
            }
            (None, None) => NamespaceSet::Any,
        };
        let mut out = Wildcard {
            namespaces,
            not_names: Vec::new(),
            not_defined: false,
            not_sibling: false,
            process: match token(node, "processContents").as_deref() {
                Some("lax") => Process::Lax,
                Some("skip") => Process::Skip,
                _ => Process::Strict,
            },
        };
        for word in words(&attribute(node, "notQName").unwrap_or_default()) {
            match word.as_str() {
                "##defined" => out.not_defined = true,
                "##definedSibling" if !is_attribute => out.not_sibling = true,
                w => {
                    if !nimloth_xdm::chars::is_qname(w) {
                        let message = format!("'{w}' is not allowed in notQName");
                        return Err(schema_error("s4s-att-invalid-value", message, node));
                    }
                    let name = self.name_in(scope, node, w)?;
                    if !out.namespaces.allows(name.namespace()) {
                        let message = format!("notQName excludes {}, which is not allowed anyway", name.readable());
                        return Err(schema_error("w-props-correct.4", message, node));
                    }
                    out.not_names.push(name);
                }
            }
        }
        Ok(out)
    }

    // Attributes ----------------------------------------------------------

    pub(super) fn finish_attribute(&mut self, id: AttributeId) -> Result<()> {
        let Some(Progress::Waiting(source)) = self.attribute_progress.insert(id, Progress::Done) else {
            return Ok(());
        };
        let Source { node, scope, name } = &source;
        let Some(name) = name.clone() else { return Ok(()) };
        self.schema.attributes[id.index()] = self.attribute_declaration(node, scope, name)?;
        Ok(())
    }

    fn attribute_declaration(&mut self, node: &Node, scope: &Scope, name: QName) -> Result<AttributeDecl> {
        if name.local_name() == "xmlns" {
            return Err(schema_error("no-xmlns", "an attribute cannot be named xmlns", node));
        }
        if name.namespace() == Some(namespaces::XSI) {
            let message = "attributes of the schema instance namespace cannot be declared";
            return Err(schema_error("no-xsi", message, node));
        }
        let ty = match (token(node, "type"), schema_children(node).first()) {
            (Some(_), Some(_)) => {
                return Err(schema_error(
                    "src-attribute.4",
                    "a type attribute and an inline type are both given",
                    node,
                ));
            }
            (Some(ty), None) => self.simple_reference(scope, node, &ty)?,
            (None, Some(inline)) => self.anonymous_simple_type(inline, &scope.plain())?,
            (None, None) => ANY_SIMPLE_TYPE,
        };
        let xdm = self.xdm(ty);
        self.check_notation(&xdm, node)?;
        let value = match self.value_attribute("src-attribute.1", node)? {
            Some((fixed, text)) => Some(self.value_constraint("a-props-correct.2", node, &xdm, fixed, &text)?),
            None => None,
        };
        Ok(AttributeDecl { name, ty, value, inheritable: is_true(node, "inheritable") })
    }

    /// The attribute use for an `attribute` element within a type or group;
    /// `None` if it is prohibited.
    fn attribute_use(&mut self, node: &Node, scope: &Scope) -> Result<(QName, Option<AttributeUse>)> {
        let usage = token(node, "use").unwrap_or_else(|| "optional".to_owned());
        let value = self.value_attribute("src-attribute.1", node)?;
        if matches!(value, Some((false, _))) && usage != "optional" {
            let message = format!("a default value cannot be combined with use='{usage}'");
            return Err(schema_error("src-attribute.2", message, node));
        }
        if matches!(value, Some((true, _))) && usage == "prohibited" {
            let message = "a fixed value cannot be combined with use='prohibited'";
            return Err(schema_error("src-attribute.5", message, node));
        }
        let (name, id) = match (token(node, "ref"), token(node, "name")) {
            (Some(reference), None) => {
                let has = |n: &str| node.attribute(None, n).is_some();
                if has("type") || has("form") || has("targetNamespace") || !schema_children(node).is_empty() {
                    let message = "a reference to an attribute cannot declare its type or form";
                    return Err(schema_error("src-attribute.3.2", message, node));
                }
                let name = self.qname(scope, node, &reference)?;
                let id = match self.schema.attribute_names.get(&name).copied() {
                    Some(id) => id,
                    None => self.xml_attribute(&name).ok_or_else(|| self.not_found("attribute", &name, node))?,
                };
                self.finish_attribute(id)?;
                (name, id)
            }
            (None, Some(_)) => {
                let name = self.local_name("src-attribute.6", node, scope, false)?;
                let decl = self.attribute_declaration(node, &scope.plain(), name.clone())?;
                let id = AttributeId(self.schema.attributes.len() as u32);
                self.schema.attributes.push(decl);
                (name, id)
            }
            _ => {
                let message = "an attribute needs either a name or a ref attribute";
                return Err(schema_error("src-attribute.3.1", message, node));
            }
        };
        if usage == "prohibited" {
            return Ok((name, None));
        }
        let decl = self.schema.attribute(id);
        let value = match value {
            Some((fixed, text)) => {
                let xdm = self.xdm(decl.ty);
                let own = self.value_constraint("au-props-correct.2", node, &xdm, fixed, &text)?;
                if decl.value.as_ref().is_some_and(|d| d.fixed && (!own.fixed || own.key != d.key)) {
                    let message = "the value contradicts the fixed value of the attribute declaration";
                    return Err(schema_error("au-props-correct.3", message, node));
                }
                Some(own)
            }
            None => decl.value.clone(),
        };
        let inheritable = match node.attribute(None, "inheritable") {
            Some(_) => is_true(node, "inheritable"),
            None => decl.inheritable,
        };
        Ok((name, Some(self.new_use(id, usage == "required", value, inheritable))))
    }

    fn new_use(
        &mut self,
        decl: AttributeId,
        required: bool,
        value: Option<ValueConstraint>,
        inheritable: bool,
    ) -> AttributeUse {
        self.uses += 1;
        AttributeUse { decl, required, value, inheritable, serial: self.uses }
    }

    /// The attributes of the XML namespace, for schemas that import it
    /// without a schema document that is available.
    fn xml_attribute(&mut self, name: &QName) -> Option<AttributeId> {
        if name.namespace() != Some(namespaces::XML) {
            return None;
        }
        let ty = match name.local_name() {
            "lang" => {
                // xml:lang may be empty to cancel an inherited language.
                let empty = crate::facets::Facets {
                    enumeration: Some(Arc::new(HashSet::from([values_key(&[nimloth_xdm::AtomicValue::string("")])]))),
                    white_space: Some(Facet { value: WhiteSpace::Preserve, fixed: false }),
                    ..Default::default()
                };
                let empty = self.builtin_member(AtomicType::String, empty);
                let ty = SchemaType {
                    name: None,
                    base: SchemaType::builtin("anySimpleType"),
                    variety: nimloth_xdm::schema::Variety::Union(vec![
                        SchemaType::of_atomic(AtomicType::Language),
                        self.xdm(empty),
                    ]),
                    restricted_union: false,
                    simple: None,
                    owner: None,
                    asserted: false,
                };
                self.add_simple(Arc::new(ty), ANY_SIMPLE_TYPE, Derivations::UNION, Arc::default())
            }
            "space" => {
                let values = ["default", "preserve"].map(|v| {
                    let value = SchemaType::of_atomic(AtomicType::NcName)
                        .parse(v, &ValueContext::new(&|_| None, &WorkBudget::unlimited()))
                        .unwrap_or_default();
                    values_key(&value)
                });
                let facets =
                    crate::facets::Facets { enumeration: Some(Arc::new(HashSet::from(values))), ..Default::default() };
                self.builtin_member(AtomicType::NcName, facets)
            }
            "base" => self.schema.type_names.get(&xs("anyURI")).copied()?,
            "id" => self.schema.type_names.get(&xs("ID")).copied()?,
            _ => return None,
        };
        Some(self.builtin_attribute(name.clone(), ty))
    }

    fn builtin_member(&mut self, base: AtomicType, facets: crate::facets::Facets) -> TypeId {
        let facets = Arc::new(facets);
        let ty = SchemaType {
            name: None,
            base: Some(SchemaType::of_atomic(base)),
            variety: nimloth_xdm::schema::Variety::Atomic(base),
            restricted_union: false,
            simple: Some(facets.clone()),
            owner: None,
            asserted: false,
        };
        let base = self.schema.type_names.get(&xs(base.local_name())).copied().unwrap_or(ANY_SIMPLE_TYPE);
        self.add_simple(Arc::new(ty), base, Derivations::RESTRICTION, facets)
    }

    /// The attribute declarations directly within `node`.
    fn attribute_parts(&mut self, node: &Node, scope: &Scope) -> Result<Rc<AttributeParts>> {
        let key = (node.clone(), scope.document);
        if let Some(parts) = self.attribute_parts.get(&key) {
            return Ok(Rc::clone(parts));
        }
        let mut parts = AttributeParts { uses: Vec::new(), prohibited: Vec::new(), wildcard: None, groups: Vec::new() };
        for child in schema_children(node) {
            match local(&child).as_str() {
                "attribute" => match self.attribute_use(&child, scope)? {
                    (_, Some(u)) => parts.uses.push(u),
                    (name, None) => parts.prohibited.push(name),
                },
                "anyAttribute" => parts.wildcard = Some(self.wildcard(&child, scope, true)?),
                "attributeGroup" => {
                    let reference = token(&child, "ref").unwrap_or_default();
                    self.attribute_group_reference(&child, scope, &reference, &mut parts)?;
                }
                _ => {}
            }
        }
        let parts = Rc::new(parts);
        self.attribute_parts.insert(key, Rc::clone(&parts));
        Ok(parts)
    }

    fn attribute_group_reference(
        &mut self,
        node: &Node,
        scope: &Scope,
        reference: &str,
        parts: &mut AttributeParts,
    ) -> Result<()> {
        let name = self.qname(scope, node, reference)?;
        let previous =
            scope.redefinition.as_ref().filter(|r| r.space == ComponentKind::AttributeGroup && r.name == name);
        if let Some(r) = previous.cloned() {
            r.used.set(r.used.get() + 1);
            let scope = self.scope_of(ComponentKind::AttributeGroup, &name, &r.previous);
            parts.groups.push((r.previous.node.clone(), scope));
            return Ok(());
        }
        if let Some(d) = self.loader.definitions.get(&(ComponentKind::AttributeGroup, name.clone())).cloned() {
            let scope = self.scope_of(ComponentKind::AttributeGroup, &name, &d);
            parts.groups.push((d.node, scope));
            return Ok(());
        }
        if name.is(Some(namespaces::XML), "specialAttrs") {
            for attribute in ["base", "lang", "space", "id"] {
                let name = QName::with_prefix(Some("xml"), Some(namespaces::XML), attribute);
                let known = self.schema.attribute_names.get(&name).copied();
                if let Some(id) = known.or_else(|| self.xml_attribute(&name)) {
                    let attribute_use = self.new_use(id, false, None, false);
                    parts.uses.push(attribute_use);
                }
            }
            return Ok(());
        }
        Err(self.not_found("attribute group", &name, node))
    }

    /// All attributes of a complex type or attribute group. References
    /// between groups may be circular (§3.6.2.1).
    pub(super) fn attribute_set(&mut self, node: &Node, scope: &Scope, defaults: bool) -> Result<AttributeSet> {
        let direct = self.attribute_parts(node, scope)?;
        let mut out = AttributeSet { prohibited: direct.prohibited.clone(), ..AttributeSet::default() };
        let mut visited: HashSet<(Node, usize)> = HashSet::from([(node.clone(), scope.document)]);
        let mut pending = vec![Rc::clone(&direct)];
        if defaults {
            let document = self.loader.documents.get(scope.document).map(|d| d.root.clone());
            if let Some((root, name)) = document.and_then(|root| token(&root, "defaultAttributes").map(|n| (root, n))) {
                let mut parts =
                    AttributeParts { uses: Vec::new(), prohibited: Vec::new(), wildcard: None, groups: Vec::new() };
                self.attribute_group_reference(&root, &scope.plain(), &name, &mut parts)?;
                pending.insert(0, Rc::new(parts));
            }
        }
        let mut wildcard = Intersection::default();
        // The serial numbers of the uses by name.
        let mut known: HashMap<QName, u32> = HashMap::new();
        while let Some(parts) = pending.pop() {
            self.keep_attributes(parts.uses.len())?;
            for u in &parts.uses {
                let name = self.schema.attribute(u.decl).name.clone();
                match known.get(&name) {
                    None => {
                        known.insert(name, u.serial);
                        out.uses.push(u.clone());
                    }
                    Some(serial) if *serial == u.serial => {}
                    Some(_) => {
                        let is_group = is_schema_element(node, "attributeGroup");
                        let rule = if is_group { "ag-props-correct.2" } else { "ct-props-correct.4" };
                        let message = format!("the attribute {} is declared twice", name.readable());
                        return Err(schema_error(rule, message, node));
                    }
                }
            }
            if let Some(w) = &parts.wildcard {
                self.budget().spend((w.not_names.len() / NAMES_PER_STEP) as u64)?;
                wildcard.add(w);
            }
            let mut groups = Vec::new();
            for (node, scope) in &parts.groups {
                if visited.insert((node.clone(), scope.document)) {
                    if visited.len() % GROUPS_PER_STEP == 0 {
                        self.budget().spend(1)?;
                    }
                    groups.push(self.attribute_parts(node, scope)?);
                }
            }
            groups.reverse();
            pending.extend(groups);
        }
        out.wildcard = wildcard.finish();
        Ok(out)
    }

    /// Reads the global attribute group `name` to check it.
    pub(super) fn attribute_group(&mut self, name: &QName) -> Result<()> {
        let key = (ComponentKind::AttributeGroup, name.clone());
        let mut current = self.loader.definitions.get(&key).cloned();
        // Earlier redefinitions have to satisfy the constraints as well.
        while let Some(definition) = current {
            self.attribute_group_definition(name, &definition)?;
            current = definition.redefines.map(|previous| *previous);
        }
        Ok(())
    }

    fn attribute_group_definition(&mut self, name: &QName, definition: &Definition) -> Result<()> {
        let scope = self.scope_of(ComponentKind::AttributeGroup, name, definition);
        let set = self.attribute_set(&definition.node, &scope, false)?;
        let Some(r) = &scope.redefinition else { return Ok(()) };
        let references = schema_children(&definition.node)
            .iter()
            .filter(|c| local(c) == "attributeGroup")
            .filter(|c| self.qname(&scope, c, &token(c, "ref").unwrap_or_default()).is_ok_and(|n| n == *name))
            .count();
        match references {
            0 => {
                let inner = self.scope_of(ComponentKind::AttributeGroup, name, &r.previous);
                let previous = self.attribute_set(&r.previous.node, &inner, false)?;
                self.attribute_restrictions.push((set, previous, definition.node.clone()));
            }
            1 => {}
            _ => {
                let message = "a redefined attribute group must refer to itself exactly once";
                return Err(schema_error("src-redefine.7.1", message, &definition.node));
            }
        }
        Ok(())
    }
}

/// Whether a local declaration may have a foreign target namespace: it is
/// within a restriction of a type other than `xs:anyType`.
fn in_restriction(node: &Node) -> bool {
    let mut restriction = false;
    let mut current = node.parent();
    while let Some(n) = current.filter(|n| n.kind() == NodeKind::Element) {
        match local(&n).as_str() {
            "restriction" => {
                let base = token(&n, "base").unwrap_or_default();
                let (prefix, name) = base.split_once(':').map_or((None, base.as_str()), |(p, l)| (Some(p), l));
                restriction = !(name == "anyType" && n.lookup_namespace(prefix).as_deref() == Some(namespaces::XS));
            }
            "complexType" => return restriction,
            _ => {}
        }
        current = n.parent();
    }
    false
}
