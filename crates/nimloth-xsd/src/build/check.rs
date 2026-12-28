//! Constraints that involve several finished components (XSD 1.1 Part 1
//! §3.3.6, §3.4.6, §3.8.6).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use nimloth_xdm::schema::{AttributeDeclaration, ElementDeclaration, ElementMember, SchemaType};
use nimloth_xdm::{Error, ErrorCategory, Node, QName, Result};

use super::{AttributeSet, Builder};
use crate::content::{Model, charge, check_attribution, check_restriction, check_two_steps};
use crate::facets::values_key;
use crate::identity::ConstraintKind;
use crate::model::{
    ANY_TYPE, AttributeUse, ComplexDef, Components, ConstraintId, ContentType, Derivations, ElementDecl, ElementId,
    Term, TypeId, TypeKind, ValueConstraint,
};
use crate::syntax::{limit_at, schema_error};
use crate::wildcard::{Process, Wildcard};

/// The blocking keywords of "validly substitutable as a restriction".
const AS_RESTRICTION: Derivations = Derivations::EXTENSION.union(Derivations::LIST).union(Derivations::UNION);

/// The budget of all static checks of a schema together, and of one check.
pub(super) const MAX_WORK: usize = 50_000_000;
const MAX_WORK_PER_CHECK: usize = 20_000_000;
/// The largest number of members of all substitution groups together.
const MAX_SUBSTITUTES: usize = 1_000_000;

impl Builder<'_> {
    /// Runs a check that counts down its budget. `node` is what it is about.
    fn limited<T>(&self, node: Option<&Node>, check: impl FnOnce(&mut usize) -> Result<T>) -> Result<T> {
        let allowed = usize::try_from(self.budget().remaining()).unwrap_or(usize::MAX);
        let given = self.work.get().min(MAX_WORK_PER_CHECK).min(allowed);
        let mut left = given;
        let result = check(&mut left);
        self.work.set(self.work.get() - (given - left));
        self.budget().spend_items(given - left)?;
        let stopped = result.as_ref().is_err_and(|e| e.category() == ErrorCategory::Limit);
        if stopped && given == allowed {
            // The host's limit was the one that counted.
            self.budget().spend(self.budget().remaining().saturating_add(1))?;
        }
        result.map_err(|error| match node {
            Some(node) if stopped => limit_at(&error, node),
            _ => error,
        })
    }

    /// Takes the steps for attributes that are copied into a type or a
    /// group. They are kept, so the fixed limit also bounds the memory.
    pub(super) fn keep_attributes(&self, count: usize) -> Result<()> {
        self.limited(None, |work| charge(work, count.saturating_mul(10)))
    }

    /// Attribute uses by name.
    pub(super) fn by_name<'u>(&'u self, uses: &'u [AttributeUse]) -> HashMap<&'u QName, &'u AttributeUse> {
        let name_of = |u: &AttributeUse| &self.schema.attribute(u.decl).name;
        let mut names = HashMap::with_capacity(uses.len());
        for u in uses {
            names.entry(name_of(u)).or_insert(u);
        }
        names
    }

    pub(super) fn finish(mut self) -> Result<(Components, Vec<Error>)> {
        self.drain()?;
        self.resolve_references()?;
        self.check_elements()?;
        self.substitution_groups()?;
        self.compile_models()?;
        for index in 0..self.schema.types.len() {
            self.tolerating(|b| b.check_derivation(TypeId(index as u32)))?;
        }
        for (own, previous, node) in std::mem::take(&mut self.group_restrictions) {
            let model = |particle| {
                let content = ContentType::Complex { mixed: false, particle, open: None };
                self.limited(Some(&node), |work| Model::new(&self.schema, &content, work))
            };
            if let (Some(own), Some(previous)) = (model(own)?, model(previous)?) {
                let problem =
                    self.limited(Some(&node), |work| check_restriction(&self.schema, &own, &previous, None, work))?;
                if let Some(problem) = problem {
                    let message = format!("the group is not a restriction of the one it redefines: {problem}");
                    return Err(schema_error("src-redefine.6.2.2", message, &node));
                }
            }
        }
        for (own, previous, node) in std::mem::take(&mut self.attribute_restrictions) {
            let AttributeSet { uses, wildcard, .. } = &previous;
            self.tolerating(|b| {
                let problem = b.restricts_attributes((&own.uses, own.wildcard.as_ref()), (uses, wildcard.as_ref()));
                problem.map_or(Ok(()), |problem| {
                    let message = format!("the group is not a restriction of the one it redefines: {problem}");
                    Err(schema_error("src-redefine.7.2.2", message, &node))
                })
            })?;
        }
        self.declare();
        Ok((self.schema, self.warnings))
    }

    /// Runs a check. If it fails only because a strict wildcard needs a global
    /// declaration, and the host permits that, the error becomes a warning.
    fn tolerating(&mut self, check: impl Fn(&Self) -> Result<()>) -> Result<()> {
        let Err(error) = check(self) else { return Ok(()) };
        if !self.allow_undeclared || error.category() == ErrorCategory::Limit {
            return Err(error);
        }
        self.tolerant = true;
        let result = check(self);
        self.tolerant = false;
        if result.is_ok() {
            self.warnings.push(error);
        }
        result
    }

    fn resolve_references(&mut self) -> Result<()> {
        for reference in std::mem::take(&mut self.references) {
            let Some(key) = self.constraint_names.get(&reference.refer).copied() else {
                return Err(self.not_found("identity constraint", &reference.refer, &reference.node));
            };
            let fields = |id: ConstraintId| self.schema.constraints[id.index()].fields.len();
            if matches!(self.schema.constraints[key.index()].kind, ConstraintKind::Keyref(_)) {
                let message = format!("{} is not a key or unique constraint", reference.refer.readable());
                return Err(schema_error("c-props-correct.1", message, &reference.node));
            }
            if fields(key) != fields(reference.constraint) {
                let message = "a keyref must have as many fields as the key it refers to";
                return Err(schema_error("c-props-correct.2", message, &reference.node));
            }
            self.schema.constraints[reference.constraint.index()].kind = ConstraintKind::Keyref(key);
        }
        for pending in std::mem::take(&mut self.constraint_references) {
            let Some(id) = self.constraint_names.get(&pending.name).copied() else {
                return Err(self.not_found("identity constraint", &pending.name, &pending.node));
            };
            let kind = match self.schema.constraints[id.index()].kind {
                ConstraintKind::Unique => "unique",
                ConstraintKind::Key => "key",
                ConstraintKind::Keyref(_) => "keyref",
            };
            if kind != pending.kind {
                let message = format!("{} is a {kind} constraint", pending.name.readable());
                return Err(schema_error("src-identity-constraint.5", message, &pending.node));
            }
            let constraints = &mut self.schema.elements[pending.element.index()].constraints;
            if !constraints.contains(&id) {
                constraints.push(id);
            }
        }
        Ok(())
    }

    fn element_node(&self, id: ElementId) -> Option<Node> {
        self.element_nodes.get(&id).cloned()
    }

    fn check_elements(&mut self) -> Result<()> {
        for pending in std::mem::take(&mut self.values) {
            let ty = self.schema.element(pending.element).ty;
            let value = match &self.schema.type_def(ty).kind {
                TypeKind::Complex(c) => match &c.content {
                    ContentType::Simple(_) => None,
                    ContentType::Complex { mixed: true, particle, .. } if particle.is_emptiable() => Some(()),
                    _ => {
                        let message = "a default or fixed value needs simple or emptiable mixed content";
                        return Err(schema_error("cos-valid-default.2", message, &pending.node));
                    }
                },
                TypeKind::Simple(_) => None,
            };
            let value = match (value, self.xdm(ty).text_type()) {
                (None, Some(text)) => {
                    self.value_constraint("e-props-correct.2", &pending.node, &text, pending.fixed, &pending.text)?
                }
                _ => ValueConstraint {
                    fixed: pending.fixed,
                    key: values_key(&[nimloth_xdm::AtomicValue::string(pending.text.as_str())]),
                    text: pending.text,
                    source: None,
                    names: Vec::new(),
                },
            };
            self.schema.elements[pending.element.index()].value = Some(value);
        }
        let error_type = self.schema.type_names.get(&super::xs("error")).copied();
        for index in 0..self.schema.elements.len() {
            let id = ElementId(index as u32);
            let Some(node) = self.element_node(id) else { continue };
            let decl = self.schema.element(id);
            let ty = self.xdm(decl.ty);
            self.check_notation(&ty, &node)?;
            for a in &decl.alternatives {
                if Some(a.ty) != error_type && !self.schema.substitutable(a.ty, decl.ty, decl.block) {
                    let message = format!(
                        "the alternative type {} is not derived from the declared type {}",
                        self.xdm(a.ty).describe(),
                        ty.describe()
                    );
                    return Err(schema_error("e-props-correct.7", message, &node));
                }
            }
            for head in &decl.heads {
                let head = self.schema.element(*head);
                if !self.schema.substitutable(decl.ty, head.ty, head.final_set) {
                    let message = format!(
                        "the type {} does not allow {} to substitute for {}",
                        ty.describe(),
                        decl.name.readable(),
                        head.name.readable()
                    );
                    return Err(schema_error("e-props-correct.4", message, &node));
                }
            }
        }
        Ok(())
    }

    /// Substitution Group OK (Transitive), §3.3.6.3.
    fn substitution_groups(&mut self) -> Result<()> {
        let mut members: HashMap<ElementId, Vec<ElementId>> = HashMap::new();
        let mut size = 0;
        for index in 0..self.schema.elements.len() {
            let member = ElementId(index as u32);
            self.budget().spend(1)?;
            let mut seen = HashSet::from([member]);
            let mut pending = self.schema.element(member).heads.clone();
            while let Some(head) = pending.pop() {
                if !seen.insert(head) {
                    continue;
                }
                size += 1;
                self.budget().spend(4)?;
                if size > MAX_SUBSTITUTES {
                    return Err(Error::limit("the substitution groups are too large"));
                }
                pending.extend(self.schema.element(head).heads.iter().copied());
                if self.may_substitute(member, head) {
                    members.entry(head).or_default().push(member);
                }
            }
        }
        self.schema.substitutes = members;
        for head in self.schema.substitutes.keys() {
            let group = self.schema.substitution_group(*head);
            let names = group.into_iter().map(|e| (self.schema.element(e).name.clone(), e)).collect();
            self.schema.substitute_names.insert(*head, Arc::new(names));
        }
        Ok(())
    }

    fn may_substitute(&self, member: ElementId, head: ElementId) -> bool {
        let head = self.schema.element(head);
        if head.block.contains(Derivations::SUBSTITUTION) {
            return false;
        }
        let block_of = |id: TypeId| self.schema.type_def(id).complex().map_or(Derivations::NONE, |c| c.block);
        let (mut methods, mut blocked) = (Derivations::NONE, head.block.union(block_of(head.ty)));
        let mut current = self.schema.element(member).ty;
        while current != head.ty {
            let def = self.schema.type_def(current);
            methods = methods.union(if def.complex().is_some() { def.method() } else { Derivations::RESTRICTION });
            let Some(next) = def.base else { break };
            if next != head.ty {
                blocked = blocked.union(block_of(next));
            }
            current = next;
        }
        !methods.contains(blocked)
    }

    /// Compiles the content models and checks each on its own.
    fn compile_models(&mut self) -> Result<()> {
        for index in 0..self.schema.types.len() {
            let id = TypeId(index as u32);
            let Some(complex) = self.schema.type_def(id).complex() else { continue };
            let content = complex.content.clone();
            let node = self.type_nodes.get(&id).cloned();
            let model = self.limited(node.as_ref(), |work| Model::new(&self.schema, &content, work))?;
            let mut names = HashMap::new();
            if let (Some(node), ContentType::Complex { particle, open, .. }) = (node, &content) {
                let mut elements: Vec<ElementId> = Vec::new();
                let mut wildcards: Vec<Arc<Wildcard>> = open.iter().map(|o| Arc::clone(&o.wildcard)).collect();
                particle.visit_terms(&mut |p| match &p.term {
                    Term::Element(id) => elements.push(*id),
                    Term::Wildcard(w) => wildcards.push(Arc::clone(w)),
                    _ => {}
                });
                names = self.limited(Some(&node), |work| self.check_consistency(&elements, &wildcards, &node, work))?;
                if let Some(conflict) =
                    self.limited(Some(&node), |work| check_attribution(&self.schema, &content, work))?
                {
                    return Err(schema_error(
                        "cos-nonambig",
                        format!("the content model is ambiguous: {conflict}"),
                        &node,
                    ));
                }
            }
            if let TypeKind::Complex(c) = &mut self.schema.types[index].kind {
                c.model = model;
                c.local_elements = names;
            }
        }
        Ok(())
    }

    /// Element Declarations Consistent (§3.8.6.3).
    fn check_consistency(
        &self,
        elements: &[ElementId],
        wildcards: &[Arc<Wildcard>],
        node: &Node,
        work: &mut usize,
    ) -> Result<HashMap<QName, ElementId>> {
        let mut names: HashMap<QName, ElementId> = HashMap::new();
        let mut seen = HashSet::new();
        for direct in elements.iter().filter(|e| seen.insert(**e)) {
            for id in self.schema.substitution_group(*direct) {
                // These tables are kept, so the budget also limits memory.
                charge(work, 10)?;
                let decl = self.schema.element(id);
                let Some(other) = names.insert(decl.name.clone(), id).filter(|o| *o != id) else { continue };
                let other = self.schema.element(other);
                let same_type = decl.ty == other.ty && self.xdm(decl.ty).name.is_some();
                if !same_type || !equivalent(decl, other) {
                    let message = format!("the element {} is declared with different types", decl.name.readable());
                    return Err(schema_error("cos-element-consistent", message, node));
                }
            }
        }
        for (name, id) in in_order(&names) {
            let Some(global) = self.schema.element_names.get(name).filter(|g| *g != id) else { continue };
            let matched = wildcards.iter().any(|w| w.process != Process::Skip && w.allows(name, || true));
            let (own, global) = (self.schema.element(*id), self.schema.element(*global));
            if matched && !equivalent(own, global) {
                let message = format!(
                    "the type alternatives of {} differ from those of the global element that a wildcard allows",
                    name.readable()
                );
                return Err(schema_error("cos-element-consistent", message, node));
            }
        }
        Ok(names)
    }

    /// Derivation Valid (Extension) and (Restriction, Complex), §3.4.6.
    fn check_derivation(&self, id: TypeId) -> Result<()> {
        let def = self.schema.type_def(id);
        let (Some(own), Some(node), Some(base_id)) = (def.complex(), self.type_nodes.get(&id), def.base) else {
            return Ok(());
        };
        let Some(base) = self.schema.type_def(base_id).complex() else { return Ok(()) };
        if base_id == ANY_TYPE {
            return Ok(());
        }
        // The declarations in base types are looked up along the chain.
        self.budget().spend_items(own.attributes.len() + base.attributes.len() + own.local_elements.len())?;
        let is_extension = own.method == Derivations::EXTENSION;
        let (rule, blocked) = if is_extension {
            ("cos-ct-extends.1.6", Derivations::NONE)
        } else {
            ("derivation-ok-restriction.4", AS_RESTRICTION)
        };
        for (name, element) in in_order(&own.local_elements) {
            let ty = self.schema.element(*element).ty;
            let (declared, visited) = self.schema.locally_declared_within(base_id, name);
            self.budget().spend_items(visited / 4)?;
            if let Some(declared) = declared {
                if !self.schema.substitutable(ty, declared, blocked) {
                    let problem = if !self.schema.derives(ty, declared, Derivations::NONE) {
                        "is not derived from that in the base type"
                    } else if self.schema.derives(ty, declared, blocked) {
                        "cannot take the place of that in the base type: its 'block' does not permit the derivation"
                    } else {
                        "is derived from that in the base type, but not by restriction"
                    };
                    let message = format!("the type of the element {} {problem}", name.readable());
                    return Err(schema_error(rule, message, node));
                }
            }
        }
        if is_extension {
            if let Some(problem) = self.two_step_problem(id)? {
                let message = format!("the extension conflicts with what a base type restricted: {problem}");
                return Err(schema_error("cos-ct-extends.1.5", message, node));
            }
            return Ok(());
        }
        let content_error = |message: String| Err(schema_error("derivation-ok-restriction.2", message, node));
        match (&own.content, &base.content) {
            (ContentType::Simple(_), _) | (ContentType::Empty, ContentType::Empty) => {}
            (ContentType::Empty, ContentType::Complex { particle, .. }) if particle.is_emptiable() => {}
            (ContentType::Empty, _) => {
                return content_error("the content is empty, but the base type requires content".to_owned());
            }
            (ContentType::Complex { mixed, .. }, ContentType::Complex { mixed: base_mixed, .. }) => {
                if *mixed && !base_mixed {
                    return content_error("mixed content cannot restrict element-only content".to_owned());
                }
                if let (Some(a), Some(b)) = (&own.model, &base.model) {
                    let subsumes = |derived, base| self.subsumes_or_strict(base, derived);
                    let problem =
                        self.limited(Some(node), |work| check_restriction(&self.schema, a, b, Some(&subsumes), work))?;
                    if let Some(problem) = problem {
                        let message =
                            format!("the content model is not a restriction of that of the base type: {problem}");
                        return Err(schema_error("cos-content-act-restrict", message, node));
                    }
                }
            }
            _ => return content_error("the base type does not have element content".to_owned()),
        }
        let attributes = (own.attributes.as_slice(), own.wildcard.as_ref());
        if let Some(problem) = self.restricts_attributes(attributes, (&base.attributes, base.wildcard.as_ref())) {
            let message = format!("the attributes are not a restriction of those of the base type: {problem}");
            return Err(schema_error("derivation-ok-restriction.3", message, node));
        }
        Ok(())
    }

    /// Clause 1.5 of Derivation Valid (Extension): the type could also be
    /// derived by one extension followed by one restriction. The steps since
    /// `xs:anyType` are collapsed into that extension, leaving out the
    /// restrictions, and the type must restrict the result.
    fn two_step_problem(&self, id: TypeId) -> Result<Option<String>> {
        let mut steps = Vec::new();
        let mut current = Some(id);
        while let Some(id) = current.filter(|id| *id != ANY_TYPE) {
            let def = self.schema.type_def(id);
            let Some(complex) = def.complex() else { break };
            steps.push(complex);
            current = def.base;
        }
        let Some(own) = steps.first().copied() else { return Ok(None) };
        let mut steps = steps.into_iter().rev();
        let Some(root) = steps.next() else { return Ok(None) };
        if steps.clone().all(|s| s.method == Derivations::EXTENSION) {
            return Ok(None);
        }
        if let Some(problem) = self.two_step_content_problem(id, own, root)? {
            return Ok(Some(problem));
        }
        let name_of = |u: &AttributeUse| &self.schema.attribute(u.decl).name;
        let mut attributes = root.attributes.clone();
        let mut known: HashSet<&QName> = attributes.iter().map(|u| &self.schema.attribute(u.decl).name).collect();
        let mut wildcard = root.wildcard.clone();
        for step in steps.filter(|s| s.method == Derivations::EXTENSION) {
            self.budget().spend_items(step.attributes.len())?;
            for u in &step.attributes {
                if known.insert(name_of(u)) {
                    attributes.push(u.clone());
                }
            }
            wildcard = match (wildcard, &step.wildcard) {
                // As in the definition of the step, its own wildcard says how attributes are validated.
                (Some(a), Some(b)) => Some(b.union(&a)),
                (a, b) => a.or_else(|| b.clone()),
            };
        }
        Ok(self.restricts_attributes((&own.attributes, own.wildcard.as_ref()), (&attributes, wildcard.as_ref())))
    }

    /// The same for the content, where any extension counts.
    fn two_step_content_problem(&self, id: TypeId, own: &ComplexDef, root: &ComplexDef) -> Result<Option<String>> {
        let Some(model) = &own.model else { return Ok(None) };
        let subsumes = |specific, general| self.subsumes_or_strict(general, specific);
        let same_type = |specific, general| {
            let (s, g) = (self.schema.element(specific), self.schema.element(general));
            self.schema.substitutable(s.ty, g.ty, AS_RESTRICTION) && equivalent(s, g)
        };
        self.limited(self.type_nodes.get(&id), |work| {
            check_two_steps(&self.schema, model, &root.content, &subsumes, &same_type, work)
        })
    }

    /// The same as `subsumes`; without `general` a strict wildcard matches the
    /// element, which then needs a global declaration.
    fn subsumes_or_strict(&self, general: Option<ElementId>, specific: ElementId) -> Option<String> {
        match general {
            Some(general) => self.subsumes(general, specific),
            None if self.tolerant => None,
            None => Some("the base type needs a global declaration".to_owned()),
        }
    }

    /// Whether the element declaration `general` subsumes `specific`
    /// (§3.4.6.4); returns what is wrong.
    fn subsumes(&self, general: ElementId, specific: ElementId) -> Option<String> {
        let (g, s) = (self.schema.element(general), self.schema.element(specific));
        let problem = if s.nillable && !g.nillable {
            "it is nillable"
        } else if g
            .value
            .as_ref()
            .is_some_and(|v| v.fixed && !s.value.as_ref().is_some_and(|w| w.fixed && w.key == v.key))
        {
            "it does not have the same fixed value"
        } else if !g.constraints.iter().all(|c| s.constraints.contains(c)) {
            "it lacks an identity constraint"
        } else if !s.block.includes(g.block) {
            "it blocks fewer substitutions"
        } else if !self.schema.substitutable(s.ty, g.ty, AS_RESTRICTION) {
            "its type is not a restriction"
        } else if !equivalent(s, g) {
            "its type alternatives differ"
        } else {
            return None;
        };
        Some(problem.to_owned())
    }

    /// Clause 3 of Derivation Valid (Restriction, Complex): every set of
    /// attributes valid for `own` is valid for `base`, with bindings that
    /// are at least as strict.
    fn restricts_attributes(
        &self,
        own: (&[AttributeUse], Option<&Wildcard>),
        base: (&[AttributeUse], Option<&Wildcard>),
    ) -> Option<String> {
        let name_of = |u: &AttributeUse| &self.schema.attribute(u.decl).name;
        let (own_names, base_names) = (self.by_name(own.0), self.by_name(base.0));
        let find = |uses: &HashMap<&QName, &AttributeUse>, name: &QName| uses.get(name).map(|u| (*u).clone());
        // What a wildcard makes of a name: a use of the global declaration
        // or the mode of the wildcard.
        let through = |w: &Wildcard, name: &QName| -> Result<AttributeUse, Process> {
            match self.schema.attribute_names.get(name) {
                Some(id) if w.process != Process::Skip => Ok(AttributeUse {
                    decl: *id,
                    required: false,
                    value: self.schema.attribute(*id).value.clone(),
                    inheritable: self.schema.attribute(*id).inheritable,
                    serial: 0,
                }),
                _ => Err(w.process),
            }
        };
        let subsumes = |g: &Result<AttributeUse, Process>, s: &Result<AttributeUse, Process>| match (g, s) {
            (Err(Process::Skip), _) => true,
            (Err(Process::Lax), s) => !matches!(s, Err(Process::Skip)),
            (Err(Process::Strict), s) => matches!(s, Err(Process::Strict)) || self.tolerant && s.is_ok(),
            (Ok(_), Err(_)) => false,
            (Ok(g), Ok(s)) => {
                let (gt, st) = (self.schema.attribute(g.decl).ty, self.schema.attribute(s.decl).ty);
                let fixed = g.value.as_ref().filter(|v| v.fixed);
                self.schema.derives(st, gt, Derivations::NONE)
                    && fixed.is_none_or(|v| s.value.as_ref().is_some_and(|w| w.fixed && w.key == v.key))
                    && g.inheritable == s.inheritable
            }
        };
        for u in own.0 {
            let name = name_of(u);
            let general = match (find(&base_names, name), base.1) {
                (Some(b), _) => {
                    if b.serial == u.serial {
                        continue;
                    }
                    if b.required && !u.required {
                        return Some(format!("{} is required in the base type", name.readable()));
                    }
                    Ok(b)
                }
                (None, Some(w)) if w.allows(name, || self.schema.is_global_attribute(name)) => through(w, name),
                _ => return Some(format!("the base type does not allow {}", name.readable())),
            };
            if !subsumes(&general, &Ok(u.clone())) {
                let otherwise = general.map(|general| AttributeUse { inheritable: u.inheritable, ..general });
                let what = match subsumes(&otherwise, &Ok(u.clone())) {
                    true => "is inheritable in only one of the types",
                    false => "is less constrained than in the base type",
                };
                return Some(format!("{} {what}", name.readable()));
            }
        }
        for b in base.0 {
            let name = name_of(b);
            if own_names.contains_key(name) {
                continue;
            }
            if b.required {
                return Some(format!("{} is required in the base type", name.readable()));
            }
            if let Some(w) = own.1.filter(|w| w.allows(name, || self.schema.is_global_attribute(name))) {
                if !subsumes(&Ok(b.clone()), &through(w, name)) {
                    return Some(format!("the wildcard allows arbitrary values of {}", name.readable()));
                }
            }
        }
        if let Some(w) = own.1 {
            let Some(b) = base.1 else { return Some("the base type has no attribute wildcard".to_owned()) };
            let mut b = b.clone();
            b.not_names.retain(|n| !base_names.contains_key(n));
            if !w.is_subset(&b) {
                return Some("the wildcard allows more attributes".to_owned());
            }
            if w.process < b.process {
                return Some("the wildcard validates attributes less strictly".to_owned());
            }
        }
        None
    }

    /// Fills the declarations that XPath expressions can refer to.
    fn declare(&mut self) {
        for (name, id) in &self.schema.element_names {
            let decl = self.schema.element(*id);
            let members = self
                .schema
                .substitution_group(*id)
                .iter()
                .map(|e| self.schema.element(*e))
                .filter(|e| !e.is_abstract)
                .map(|e| ElementMember { name: e.name.clone(), ty: self.xdm(e.ty), nillable: e.nillable })
                .collect();
            let ty: Arc<SchemaType> = self.xdm(decl.ty);
            let declaration = ElementDeclaration { name: name.clone(), ty, nillable: decl.nillable, members };
            self.schema.element_declarations.insert(name.clone(), Arc::new(declaration));
        }
        for (name, id) in &self.schema.attribute_names {
            let ty = self.xdm(self.schema.attribute(*id).ty);
            let declaration = AttributeDeclaration { name: name.clone(), ty };
            self.schema.attribute_declarations.insert(name.clone(), Arc::new(declaration));
        }
    }
}

/// The declarations in the order in which they were read, so that work and
/// messages do not depend on the order in hash tables.
fn in_order(names: &HashMap<QName, ElementId>) -> Vec<(&QName, &ElementId)> {
    let mut out: Vec<_> = names.iter().collect();
    out.sort_by_key(|(_, id)| id.0);
    out
}

/// Whether two declarations have equivalent type tables, or none (§3.8.6.3).
fn equivalent(a: &ElementDecl, b: &ElementDecl) -> bool {
    if a.alternatives.is_empty() || b.alternatives.is_empty() {
        return a.alternatives.is_empty() && b.alternatives.is_empty();
    }
    // Without an alternative for all others, that is the declared type (§3.3.2.1).
    let default = |decl: &ElementDecl| decl.alternatives.iter().find(|x| x.test.is_none()).map_or(decl.ty, |x| x.ty);
    let tested = |decl: &'_ ElementDecl| decl.alternatives.iter().filter(|x| x.test.is_some()).count();
    let mut pairs = a.alternatives.iter().zip(&b.alternatives);
    default(a) == default(b)
        && tested(a) == tested(b)
        && pairs.all(|(x, y)| match (&x.test, &y.test) {
            (Some(tx), Some(ty)) => x.ty == y.ty && tx.is_equivalent(ty),
            // The last one of either.
            _ => true,
        })
}
