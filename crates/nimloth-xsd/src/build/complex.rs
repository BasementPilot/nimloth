//! Complex type definitions (XSD 1.1 Part 1 §3.4.2).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use nimloth_xdm::{Error, Node, QName, Result};

use super::declarations::{DERIVED, is_true};
use super::{Builder, Scope, Source};
use crate::loader::{derivations, token};
use crate::model::{
    ANY_TYPE, ComplexDef, ContentType, Derivations, OpenContent, Particle, Term, TypeDef, TypeId, TypeKind,
};
use crate::syntax::{local, schema_children, schema_error};

/// The longest chain of derivations.
const MAX_DERIVATIONS: usize = 1000;

impl Builder<'_> {
    /// Limits how long chains of derived types can get.
    pub(super) fn check_derivation_depth(&self, base: TypeId) -> Result<()> {
        let mut depth = 0;
        let mut current = Some(base);
        while let Some(id) = current {
            depth += 1;
            if depth > MAX_DERIVATIONS {
                return Err(Error::limit(format!("a type is derived in more than {MAX_DERIVATIONS} steps")));
            }
            current = self.schema.type_def(id).base;
        }
        self.budget().spend_items(depth / 16)
    }

    pub(super) fn complex_type(&mut self, source: &Source) -> Result<TypeDef> {
        let Source { node, scope, .. } = source;
        let children = schema_children(node);
        let wrapper = children.first().filter(|c| matches!(local(c).as_str(), "simpleContent" | "complexContent"));
        let derivation = wrapper.and_then(|w| schema_children(w).into_iter().next());
        let is_simple = wrapper.is_some_and(|w| local(w) == "simpleContent");
        let (base, method) = match &derivation {
            Some(d) => {
                let base = self.type_reference(scope, d, &token(d, "base").unwrap_or_default())?;
                let is_extension = local(d) == "extension";
                (base, if is_extension { Derivations::EXTENSION } else { Derivations::RESTRICTION })
            }
            None => (ANY_TYPE, Derivations::RESTRICTION),
        };
        if scope.redefinition.as_ref().is_some_and(|r| r.type_id.is_some() && r.type_id != Some(base)) {
            return Err(schema_error("src-redefine.5", "a redefined type must be derived from itself", node));
        }
        self.finish_type(base)?;
        self.check_derivation_depth(base)?;
        let body = derivation.unwrap_or_else(|| node.clone());
        let (base_final, rule) = match &self.schema.type_def(base).kind {
            TypeKind::Simple(_) if method == Derivations::RESTRICTION => {
                let message = "a complex type cannot be a restriction of a simple type";
                return Err(schema_error("ct-props-correct.2", message, &body));
            }
            TypeKind::Simple(s) => (s.final_set, "cos-ct-extends.2.2"),
            TypeKind::Complex(c) if method == Derivations::EXTENSION => (c.final_set, "cos-ct-extends.1.1"),
            TypeKind::Complex(c) => (c.final_set, "derivation-ok-restriction.1"),
        };
        if base_final.contains(method) {
            let message = format!("{} is final for this derivation", self.xdm(base).describe());
            return Err(schema_error(rule, message, &body));
        }
        let content = if is_simple {
            if is_true(node, "mixed") {
                return Err(schema_error("src-ct.1", "simple content cannot be mixed", node));
            }
            self.simple_content(&body, scope, base, method)?
        } else {
            let mixed = match wrapper.and_then(|w| w.attribute(None, "mixed").map(|_| is_true(w, "mixed"))) {
                Some(inner) => {
                    if node.attribute(None, "mixed").is_some() && is_true(node, "mixed") != inner {
                        let message = "complexType and complexContent disagree on mixed";
                        return Err(schema_error("src-ct.5", message, node));
                    }
                    inner
                }
                None => is_true(node, "mixed"),
            };
            self.complex_content(&body, scope, base, method, mixed)?
        };

        let defaults = !token(node, "defaultAttributesApply").is_some_and(|v| v == "false" || v == "0");
        let set = self.attribute_set(&body, &scope.plain(), defaults)?;
        let (mut attributes, mut wildcard) = (set.uses, set.wildcard);
        if let Some(base) = self.schema.type_def(base).complex() {
            self.keep_attributes(base.attributes.len())?;
            let own_names = self.by_name(&attributes);
            let prohibited: HashSet<&QName> = set.prohibited.iter().collect();
            let mut inherited_uses = Vec::new();
            for inherited in &base.attributes {
                let name = &self.schema.attribute(inherited.decl).name;
                let own = own_names.get(name);
                if method == Derivations::RESTRICTION {
                    if own.is_none() && !prohibited.contains(name) {
                        inherited_uses.push(inherited.clone());
                    }
                } else if own.is_none() {
                    inherited_uses.push(inherited.clone());
                } else if own.is_some_and(|u| u.serial != inherited.serial) {
                    let message = format!("the base type already has the attribute {}", name.readable());
                    return Err(schema_error("ct-props-correct.4", message, &body));
                }
            }
            attributes.extend(inherited_uses);
            if method == Derivations::EXTENSION {
                wildcard = match (wildcard, &base.wildcard) {
                    (Some(own), Some(base)) => Some(own.union(base)),
                    (own, base) => own.or_else(|| base.clone()),
                };
            }
        }

        let mut assertions = self.schema.type_def(base).complex().map(|c| c.assertions.clone()).unwrap_or_default();
        for child in schema_children(&body).iter().filter(|c| local(c) == "assert") {
            match self.test(scope, child, true)? {
                Some(test) => assertions.push(test),
                None => return Err(schema_error("s4s-att-must-appear", "attribute 'test' is missing", child)),
            }
        }

        let document = self.loader.documents.get(scope.document);
        let block = match token(node, "block") {
            Some(text) => derivations(&text, DERIVED),
            None => document.map_or(Derivations::NONE, |d| d.block_default.intersect(DERIVED)),
        };
        let final_set = match token(node, "final") {
            Some(text) => derivations(&text, DERIVED),
            None => document.map_or(Derivations::NONE, |d| d.final_default.intersect(DERIVED)),
        };
        let xdm = self.complex_xdm(source, base, &content, !assertions.is_empty());
        let def = ComplexDef {
            is_abstract: is_true(node, "abstract"),
            block,
            final_set,
            method,
            content,
            attributes,
            wildcard,
            assertions,
            model: None,
            local_elements: HashMap::new(),
        };
        Ok(TypeDef { xdm, base: Some(base), kind: TypeKind::Complex(Box::new(def)) })
    }

    /// §3.4.2.2
    fn simple_content(&mut self, node: &Node, scope: &Scope, base: TypeId, method: Derivations) -> Result<ContentType> {
        let base_content = self.schema.type_def(base).complex().map(|c| c.content.clone());
        if method == Derivations::EXTENSION {
            return match base_content {
                None => Ok(ContentType::Simple(base)),
                Some(ContentType::Simple(id)) => Ok(ContentType::Simple(id)),
                Some(_) => {
                    let message = format!("{} does not have simple content", self.xdm(base).describe());
                    Err(schema_error("cos-ct-extends.1.4", message, node))
                }
            };
        }
        let children = schema_children(node);
        let inline = children.first().filter(|c| local(c) == "simpleType");
        let start = match (base_content, inline) {
            (Some(ContentType::Simple(id)), None) => id,
            (Some(ContentType::Simple(id)), Some(inline)) => {
                let own = self.anonymous_simple_type(inline, &scope.plain())?;
                if !self.schema.derives(own, id, Derivations::NONE) {
                    let message = "the simple type is not derived from that of the base type";
                    return Err(schema_error("derivation-ok-restriction.2.2.2.1", message, inline));
                }
                own
            }
            (Some(ContentType::Complex { mixed: true, particle, .. }), Some(inline)) if particle.is_emptiable() => {
                self.anonymous_simple_type(inline, &scope.plain())?
            }
            (Some(ContentType::Complex { mixed: true, particle, .. }), None) if particle.is_emptiable() => {
                let message = "a restriction of mixed content to simple content needs a simpleType child";
                return Err(schema_error("cos-st-restricts.1.1", message, node));
            }
            _ => {
                let message = format!("{} cannot be restricted to simple content", self.xdm(base).describe());
                return Err(schema_error("derivation-ok-restriction.2", message, node));
            }
        };
        let facets: Vec<Node> = children
            .into_iter()
            .filter(|c| {
                !matches!(local(c).as_str(), "simpleType" | "attribute" | "attributeGroup" | "anyAttribute" | "assert")
            })
            .collect();
        // The restriction always defines a simple type, so the special types
        // cannot be restricted even without facets (§3.4.2.2 clause 1).
        let is_plain = facets.is_empty() && crate::syntax::unknown_facet(node).is_none();
        if is_plain && !super::simple::is_special(&self.xdm(start)) {
            return Ok(ContentType::Simple(start));
        }
        let def = self.restrict(start, &facets, &scope.plain(), (None, None), Derivations::NONE, node)?;
        Ok(ContentType::Simple(self.add_type(def.xdm, def.base, def.kind)))
    }

    /// §3.4.2.3.3
    fn complex_content(
        &mut self,
        node: &Node,
        scope: &Scope,
        base: TypeId,
        method: Derivations,
        mixed: bool,
    ) -> Result<ContentType> {
        let Some(base_content) = self.schema.type_def(base).complex().map(|c| c.content.clone()) else {
            let message = "complex content cannot extend a simple type";
            return Err(schema_error("cos-ct-extends.2.1", message, node));
        };
        let plain = scope.plain();
        let children = schema_children(node);
        let group = children.iter().find(|c| matches!(local(c).as_str(), "group" | "all" | "choice" | "sequence"));
        let explicit = match group {
            None => None,
            Some(g) => {
                let particle = self.particle(g, &plain)?;
                let without_children = schema_children(g).is_empty()
                    && match local(g).as_str() {
                        "all" | "sequence" => true,
                        "choice" => particle.as_ref().is_some_and(|p| p.min == 0),
                        _ => false,
                    };
                particle.filter(|_| !without_children)
            }
        };
        let is_empty = explicit.is_none();
        let effective = explicit.or_else(|| mixed.then(Particle::empty_sequence));
        let simple_case = |effective: Option<Particle>| match effective {
            None => ContentType::Empty,
            Some(particle) => ContentType::Complex { mixed, particle, open: None },
        };
        let content = match (method == Derivations::EXTENSION, base_content) {
            (true, ContentType::Simple(_)) => {
                let message = "complex content cannot extend simple content";
                return Err(schema_error("cos-ct-extends.1.4", message, node));
            }
            (false, _) | (true, ContentType::Empty) => simple_case(effective),
            (true, ContentType::Complex { mixed: base_mixed, particle: base, open }) => match effective {
                None => ContentType::Complex { mixed: base_mixed, particle: base, open },
                Some(own) => {
                    if base_mixed != mixed {
                        let message = "an extension must be mixed exactly if the base type is";
                        return Err(schema_error("cos-ct-extends.1.4.3.2.2.1", message, node));
                    }
                    let particle = match (&base.term, &own.term) {
                        (Term::All(_), _) if is_empty => base,
                        (Term::All(a), Term::All(b)) => {
                            if own.min != base.min {
                                let message = "the all group must have the same minOccurs as that of the base type";
                                return Err(schema_error("cos-particle-extend.3.1", message, node));
                            }
                            let items = a.iter().chain(b.iter()).cloned().collect();
                            Particle { min: own.min, max: Some(1), term: Term::All(Arc::new(items)) }
                        }
                        (Term::All(_), _) | (_, Term::All(_)) => {
                            let message = "an all group can only be extended by an all group";
                            return Err(schema_error("cos-all-limited.1.2", message, node));
                        }
                        // Long chains of extensions stay flat.
                        (Term::Sequence(items), _) if (base.min, base.max) == (1, Some(1)) => {
                            let items = items.iter().cloned().chain([own]).collect();
                            Particle::once(Term::Sequence(Arc::new(items)))
                        }
                        _ => Particle::once(Term::Sequence(Arc::new(vec![base, own]))),
                    };
                    ContentType::Complex { mixed, particle, open }
                }
            },
        };
        self.open_content(node, &plain, content)
    }

    /// Adds the open content of the type or the schema document (steps 5
    /// and 6 of §3.4.2.3.3).
    fn open_content(&mut self, node: &Node, scope: &Scope, content: ContentType) -> Result<ContentType> {
        let own = schema_children(node).into_iter().find(|c| local(c) == "openContent");
        let element = match own {
            Some(own) => {
                let has_any = !schema_children(&own).is_empty();
                let is_none = token(&own, "mode").as_deref() == Some("none");
                if is_none && has_any {
                    return Err(schema_error("src-ct.4", "openContent with mode='none' cannot have a wildcard", &own));
                }
                if !is_none && !has_any {
                    return Err(schema_error("src-ct.3", "openContent needs an xs:any child", &own));
                }
                Some(own)
            }
            None => {
                let default = self.loader.documents.get(scope.document).and_then(|d| d.default_open_content.clone());
                default.filter(|d| !matches!(content, ContentType::Empty) || is_true(d, "appliesToEmpty"))
            }
        };
        let Some(element) = element else { return Ok(content) };
        let mode = token(&element, "mode");
        let any = schema_children(&element).into_iter().next();
        let Some(any) = any.filter(|_| mode.as_deref() != Some("none")) else { return Ok(content) };
        let mut wildcard = self.wildcard(&any, scope, false)?;
        let (mixed, particle, inherited) = match content {
            ContentType::Complex { mixed, particle, open } => (mixed, particle, open),
            _ => (false, Particle::empty_sequence(), None),
        };
        let suffix = mode.as_deref() == Some("suffix");
        if let Some(inherited) = inherited {
            if suffix && !inherited.suffix {
                let message = "interleaved open content cannot be extended to suffix open content";
                return Err(schema_error("cos-ct-extends.1.4.3.2.2.3", message, &element));
            }
            wildcard = wildcard.union(&inherited.wildcard);
        }
        let open = Some(OpenContent { suffix, wildcard: Arc::new(wildcard) });
        Ok(ContentType::Complex { mixed, particle, open })
    }

    /// Adds a finished simple type without a definition in a schema document.
    pub(super) fn add_simple(
        &mut self,
        xdm: Arc<nimloth_xdm::SchemaType>,
        base: TypeId,
        method: Derivations,
        facets: Arc<crate::facets::Facets>,
    ) -> TypeId {
        let def = crate::model::SimpleDef { final_set: Derivations::NONE, method, facets };
        self.add_type(xdm, Some(base), TypeKind::Simple(def))
    }
}
