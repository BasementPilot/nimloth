//! Simple type definitions (XSD 1.1 Part 1 §3.16, Part 2 §4.3).

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use nimloth_functions::SchemaPattern;
use nimloth_xdm::chars::collapse_whitespace;
use nimloth_xdm::schema::{TypeOwner, ValueContext, Variety};
use nimloth_xdm::{AtomicType, AtomicValue, Error, ErrorCategory, Node, Result, SchemaType};

use super::{Builder, Scope, Source};
use crate::facets::{Bound, Facet, Facets, PatternStep, Timezone, WhiteSpace, is_applicable, schema_order, values_key};
use crate::loader::{attribute, derivations, token};
use crate::model::{ANY_SIMPLE_TYPE, Derivations, SimpleDef, TypeDef, TypeId, TypeKind};
use crate::syntax::{local, schema_children, schema_error};

const ALL_SIMPLE: Derivations = Derivations::NONE
    .union(Derivations::EXTENSION)
    .union(Derivations::RESTRICTION)
    .union(Derivations::LIST)
    .union(Derivations::UNION);

/// A count, clamped to what can ever matter.
pub(super) fn count(text: &str) -> u64 {
    let digits = text.trim_start_matches(['+', '-']).trim_start_matches('0');
    if digits.is_empty() { 0 } else { digits.parse().unwrap_or(u64::MAX) }
}

impl Builder<'_> {
    pub(super) fn simple_final(&self, scope: &Scope, node: &Node) -> Derivations {
        match token(node, "final") {
            Some(text) => derivations(&text, ALL_SIMPLE),
            None => self
                .loader
                .documents
                .get(scope.document)
                .map_or(Derivations::NONE, |d| d.final_default.intersect(ALL_SIMPLE)),
        }
    }

    fn simple_final_of(&self, id: TypeId) -> Derivations {
        match &self.schema.type_def(id).kind {
            TypeKind::Simple(s) => s.final_set,
            TypeKind::Complex(c) => c.final_set,
        }
    }

    pub(super) fn simple_type(&mut self, source: &Source) -> Result<TypeDef> {
        let Source { node, scope, name } = source;
        let final_set = self.simple_final(scope, node);
        let Some(definition) = schema_children(node).into_iter().next() else {
            return Err(schema_error("src-simple-type", "the simple type has no definition", node));
        };
        let kind = local(&definition);
        if kind != "restriction" && scope.redefinition.is_some() {
            return Err(schema_error("src-redefine.5", "a redefined type must be derived from itself", &definition));
        }
        match kind.as_str() {
            "list" => self.list_type(source, &definition, final_set),
            "union" => self.union_type(source, &definition, final_set),
            _ => {
                let children = schema_children(&definition);
                let inline = children.first().filter(|c| local(c) == "simpleType");
                let base = match (token(&definition, "base"), inline) {
                    (Some(base), None) => self.simple_reference(scope, &definition, &base)?,
                    (None, Some(inline)) => self.anonymous_simple_type(inline, &scope.plain())?,
                    _ => {
                        let message = "a restriction needs either a base attribute or a simpleType child";
                        return Err(schema_error("src-simple-type.2", message, &definition));
                    }
                };
                if scope.redefinition.as_ref().is_some_and(|r| r.type_id.is_some() && r.type_id != Some(base)) {
                    let message = "a redefined type must be derived from itself";
                    return Err(schema_error("src-redefine.5", message, &definition));
                }
                let facets: Vec<Node> = children.into_iter().filter(|c| local(c) != "simpleType").collect();
                self.restrict(base, &facets, scope, (name.clone(), self.owner(source)), final_set, &definition)
            }
        }
    }

    /// A restriction of the simple type `base`.
    pub(super) fn restrict(
        &mut self,
        base: TypeId,
        facets: &[Node],
        scope: &Scope,
        (name, owner): (Option<nimloth_xdm::QName>, Option<TypeOwner>),
        final_set: Derivations,
        node: &Node,
    ) -> Result<TypeDef> {
        if let Some(facet) = crate::syntax::unknown_facet(node) {
            let name = facet.name().map(nimloth_xdm::QName::readable).unwrap_or_default();
            return Err(schema_error("st-props-correct.5", format!("the facet {name} is not known"), &facet));
        }
        let base_xdm = self.xdm(base);
        if is_special(&base_xdm) {
            let message = format!("{} cannot be restricted by a user-defined type", base_xdm.describe());
            return Err(schema_error("cos-st-restricts.1.1", message, node));
        }
        if self.simple_final_of(base).contains(Derivations::RESTRICTION) {
            let message = format!("{} is final for restriction", base_xdm.describe());
            return Err(schema_error("st-props-correct.3", message, node));
        }
        if scope.redefinition.is_none()
            && base_xdm.name.as_ref().is_some_and(|n| n.local_name() == "NOTATION" && is_builtin(&base_xdm))
            && !facets.iter().any(|f| local(f) == "enumeration")
        {
            let message = "a type derived from xs:NOTATION must enumerate notations";
            return Err(schema_error("enumeration-required-notation", message, node));
        }
        let base_facets = match &self.schema.type_def(base).kind {
            TypeKind::Simple(s) => Arc::clone(&s.facets),
            TypeKind::Complex(_) => Arc::default(),
        };
        let effective = self.facets(facets, scope, &base_facets, &base_xdm)?;
        let is_union = matches!(base_xdm.variety, Variety::Union(_));
        let restricted_union = is_union && (base_xdm.restricted_union || !facets.is_empty());
        let effective = Arc::new(effective);
        let simple: Option<Arc<dyn nimloth_xdm::schema::SimpleType>> =
            if is_union && !restricted_union { None } else { Some(effective.clone()) };
        let xdm = Arc::new(SchemaType {
            name,
            base: Some(Arc::clone(&base_xdm)),
            variety: base_xdm.variety.clone(),
            restricted_union,
            simple,
            owner,
            asserted: false,
        });
        let def = SimpleDef { final_set, method: Derivations::RESTRICTION, facets: effective };
        Ok(TypeDef { xdm, base: Some(base), kind: TypeKind::Simple(def) })
    }

    fn list_type(&mut self, source: &Source, node: &Node, final_set: Derivations) -> Result<TypeDef> {
        let children = schema_children(node);
        let item = match (token(node, "itemType"), children.first()) {
            (Some(item), None) => self.simple_reference(&source.scope, node, &item)?,
            (None, Some(inline)) => self.anonymous_simple_type(inline, &source.scope)?,
            _ => {
                let message = "a list needs either an itemType attribute or a simpleType child";
                return Err(schema_error("src-simple-type.3", message, node));
            }
        };
        let item_xdm = self.xdm(item);
        self.check_notation(&item_xdm, node)?;
        if is_special(&item_xdm) || !is_list_item(&item_xdm) {
            let message = format!("{} cannot be the item type of a list", item_xdm.describe());
            return Err(schema_error("cos-st-restricts.2.1", message, node));
        }
        if self.simple_final_of(item).contains(Derivations::LIST) {
            let message = format!("{} is final for list", item_xdm.describe());
            return Err(schema_error("cos-st-restricts.2.3.1.1", message, node));
        }
        let facets = Arc::new(Facets {
            white_space: Some(Facet { value: WhiteSpace::Collapse, fixed: true }),
            ..Facets::default()
        });
        let xdm = Arc::new(SchemaType {
            name: source.name.clone(),
            base: Some(self.xdm(ANY_SIMPLE_TYPE)),
            variety: Variety::List(item_xdm),
            restricted_union: false,
            simple: Some(facets.clone()),
            owner: self.owner(source),
            asserted: false,
        });
        let def = SimpleDef { final_set, method: Derivations::LIST, facets };
        Ok(TypeDef { xdm, base: Some(ANY_SIMPLE_TYPE), kind: TypeKind::Simple(def) })
    }

    fn union_type(&mut self, source: &Source, node: &Node, final_set: Derivations) -> Result<TypeDef> {
        let mut members = Vec::new();
        for name in token(node, "memberTypes").unwrap_or_default().split(' ').filter(|n| !n.is_empty()) {
            members.push(self.simple_reference(&source.scope, node, name)?);
        }
        for inline in schema_children(node) {
            members.push(self.anonymous_simple_type(&inline, &source.scope)?);
        }
        if members.is_empty() {
            let message = "a union needs a memberTypes attribute or simpleType children";
            return Err(schema_error("src-union-memberTypes-or-simpleTypes", message, node));
        }
        for member in &members {
            let xdm = self.xdm(*member);
            self.check_notation(&xdm, node)?;
            if is_special(&xdm) {
                let message = format!("{} cannot be a member of a union", xdm.describe());
                return Err(schema_error("cos-st-restricts.3.1", message, node));
            }
            if self.simple_final_of(*member).contains(Derivations::UNION) {
                let message = format!("{} is final for union", xdm.describe());
                return Err(schema_error("cos-st-restricts.3.3.1.1", message, node));
            }
        }
        let xdm = Arc::new(SchemaType {
            name: source.name.clone(),
            base: Some(self.xdm(ANY_SIMPLE_TYPE)),
            variety: Variety::Union(members.iter().map(|m| self.xdm(*m)).collect()),
            restricted_union: false,
            simple: None,
            owner: self.owner(source),
            asserted: false,
        });
        check_union_size(&xdm)?;
        let def = SimpleDef { final_set, method: Derivations::UNION, facets: Arc::default() };
        Ok(TypeDef { xdm, base: Some(ANY_SIMPLE_TYPE), kind: TypeKind::Simple(def) })
    }

    /// `xs:NOTATION` itself cannot be used (Part 2 §3.3.19).
    pub(super) fn check_notation(&self, ty: &Arc<SchemaType>, node: &Node) -> Result<()> {
        if matches!(ty.variety, Variety::Atomic(AtomicType::Notation)) && is_builtin(ty) {
            let message = "xs:NOTATION can only be used through a type that enumerates notations";
            return Err(schema_error("enumeration-required-notation", message, node));
        }
        Ok(())
    }

    /// Applies the facets of one derivation step to those of the base type.
    fn facets(&self, nodes: &[Node], scope: &Scope, base: &Facets, base_xdm: &Arc<SchemaType>) -> Result<Facets> {
        let mut out = base.clone();
        let mut seen: HashSet<String> = HashSet::new();
        let (mut sources, mut patterns) = (Vec::new(), Vec::new());
        let mut enumeration: Option<HashSet<String>> = None;
        self.budget().spend_items(out.patterns.len() + out.assertions.len())?;
        for node in nodes {
            self.budget().spend(1)?;
            let facet = local(node);
            let error = |rule: &str, message: String| Err(schema_error(rule, message, node));
            let applicable = match &base_xdm.variety {
                Variety::Atomic(t) => is_applicable(&facet, t.primitive()),
                Variety::List(_) => matches!(
                    facet.as_str(),
                    "length" | "minLength" | "maxLength" | "enumeration" | "pattern" | "whiteSpace" | "assertion"
                ),
                _ => matches!(facet.as_str(), "enumeration" | "pattern" | "assertion"),
            };
            if !applicable {
                let message = format!("the facet {facet} does not apply to {}", base_xdm.describe());
                return error("cos-applicable-facets", message);
            }
            let repeatable = matches!(facet.as_str(), "enumeration" | "pattern" | "assertion");
            if !seen.insert(facet.clone()) && !repeatable {
                return error("src-single-facet-value", format!("the facet {facet} is given more than once"));
            }
            let fixed = token(node, "fixed").is_some_and(|f| f == "true" || f == "1");
            let value = attribute(node, "value").unwrap_or_default();
            let word = collapse_whitespace(&value);
            match facet.as_str() {
                "assertion" => match self.test(scope, node, true)? {
                    Some(a) => out.assertions.push(a),
                    None => return error("s4s-att-must-appear", "attribute 'test' is missing".to_owned()),
                },
                "pattern" => {
                    self.budget().spend_items(value.len())?;
                    let pattern = SchemaPattern::new(&value)
                        .map_err(|e| schema_error("pattern-valid", format!("invalid pattern '{value}': {e}"), node))?;
                    sources.push(value);
                    patterns.push(pattern);
                }
                "enumeration" => {
                    let resolve = |p: Option<&str>| node.lookup_namespace(p);
                    let values = self
                        .with_value(|budget| base_xdm.parse(&value, &ValueContext::new(&resolve, budget)))?
                        .map_err(|e| {
                            if e.category() == ErrorCategory::Limit {
                                return Error::limit(e.message());
                            }
                            let message = format!("the enumerated value '{value}' is not valid: {}", e.message());
                            schema_error("enumeration-valid-restriction", message, node)
                        })?;
                    for v in &values {
                        if let AtomicValue::Notation(name) = v.plain() {
                            if !self.schema.notations.contains(name) {
                                return Err(self.not_found("notation", name, node));
                            }
                        }
                    }
                    enumeration.get_or_insert_with(HashSet::new).insert(values_key(&values));
                }
                "whiteSpace" => {
                    let value = match word.as_str() {
                        "preserve" => WhiteSpace::Preserve,
                        "replace" => WhiteSpace::Replace,
                        _ => WhiteSpace::Collapse,
                    };
                    if let Some(b) = &base.white_space {
                        if value < b.value || (b.fixed && value != b.value) {
                            return error("whiteSpace-valid-restriction", "whiteSpace cannot be weakened".to_owned());
                        }
                    }
                    out.white_space = Some(Facet { value, fixed });
                }
                "explicitTimezone" => {
                    let value = match word.as_str() {
                        "required" => Timezone::Required,
                        "prohibited" => Timezone::Prohibited,
                        _ => Timezone::Optional,
                    };
                    if let Some(b) = &base.timezone {
                        if value != b.value && (b.value != Timezone::Optional || b.fixed) {
                            let message = "explicitTimezone contradicts the base type".to_owned();
                            return error("timezone-valid-restriction", message);
                        }
                    }
                    out.timezone = Some(Facet { value, fixed });
                }
                "length" | "minLength" | "maxLength" | "totalDigits" | "fractionDigits" => {
                    let value = count(&word);
                    let (slot, inherited, tighter): (_, _, fn(u64, u64) -> bool) = match facet.as_str() {
                        "length" => (&mut out.length, &base.length, |new, old| new == old),
                        "minLength" => (&mut out.min_length, &base.min_length, |new, old| new >= old),
                        "maxLength" => (&mut out.max_length, &base.max_length, |new, old| new <= old),
                        "totalDigits" => (&mut out.total_digits, &base.total_digits, |new, old| new <= old),
                        _ => (&mut out.fraction_digits, &base.fraction_digits, |new, old| new <= old),
                    };
                    if facet == "totalDigits" && value == 0 {
                        return error("s4s-att-invalid-value", "totalDigits must be positive".to_owned());
                    }
                    if let Some(b) = inherited {
                        if !tighter(value, b.value) || (b.fixed && value != b.value) {
                            let message = format!("{facet} {value} contradicts the base type's {}", b.value);
                            return error(&format!("{facet}-valid-restriction"), message);
                        }
                    }
                    *slot = Some(Facet { value, fixed });
                }
                _ => self.bound(&facet, &value, fixed, node, base, base_xdm, &mut out)?,
            }
        }
        if !patterns.is_empty() {
            out.patterns.push(Arc::new(PatternStep { sources, patterns }));
        }
        if let Some(e) = enumeration {
            out.enumeration = Some(Arc::new(e));
        }
        if let Some(node) = nodes.first() {
            check_consistency(&out, base, &seen, node)?;
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn bound(
        &self,
        facet: &str,
        text: &str,
        fixed: bool,
        node: &Node,
        base: &Facets,
        base_xdm: &Arc<SchemaType>,
        out: &mut Facets,
    ) -> Result<()> {
        let builtin = match &base_xdm.variety {
            Variety::Atomic(t) => SchemaType::of_atomic(*t),
            _ => Arc::clone(base_xdm),
        };
        let values = self
            .with_value(|budget| builtin.parse(&collapse_whitespace(text), &ValueContext::new(&|_| None, budget)))?
            .map_err(|e| {
                if e.category() == ErrorCategory::Limit {
                    return Error::limit(e.message());
                }
                schema_error(&format!("{facet}-valid-restriction"), format!("invalid {facet}: {}", e.message()), node)
            })?;
        let Some(value) = values.into_iter().next() else { return Ok(()) };
        let inclusive = facet.ends_with("Inclusive");
        let is_min = facet.starts_with("min");
        let (inherited, outward) = if is_min { (&base.min, Ordering::Less) } else { (&base.max, Ordering::Greater) };
        if let Some(b) = inherited {
            let ordering = schema_order(&value, &b.value.value);
            let wider = match ordering {
                Some(Ordering::Equal) => inclusive && !b.value.inclusive,
                Some(o) => o == outward,
                None => true,
            };
            // Fixed is only the facet of this name.
            let is_fixed = match inclusive == b.value.inclusive {
                true => b.fixed && ordering != Some(Ordering::Equal),
                false => b.value.is_other_fixed,
            };
            if wider || is_fixed {
                let message = format!("{facet} {text} is outside the range of the base type");
                return Err(schema_error(&format!("{facet}-valid-restriction"), message, node));
            }
        }
        // The other bound of the base type must leave something over
        // (Part 2 §4.3.7.3 to §4.3.10.3).
        if let Some(b) = if is_min { &base.max } else { &base.min } {
            let possible = match schema_order(&value, &b.value.value) {
                Some(Ordering::Equal) => inclusive && b.value.inclusive,
                Some(o) => o == if is_min { Ordering::Less } else { Ordering::Greater },
                None => false,
            };
            if !possible {
                let message = format!("{facet} {text} excludes every value of the base type");
                return Err(schema_error(&format!("{facet}-valid-restriction"), message, node));
            }
        }
        // The value must be one of the base type (§4.3.7.1 to §4.3.10.1). Its own bound stays allowed: an exclusive one
        // is no value of it. The text need not match the patterns, as another one for the same value can.
        let is_inherited = inherited.as_ref().is_some_and(|b| {
            b.value.inclusive == inclusive && schema_order(&value, &b.value.value) == Some(Ordering::Equal)
        });
        if !is_inherited {
            let values = [value.clone().annotate(base_xdm)];
            self.with_value(|budget| base.check_values(&base_xdm.variety, &values, budget))?.map_err(|e| {
                if e.category() == ErrorCategory::Limit {
                    return Error::limit(e.message());
                }
                let message = format!("the value of {facet} is not one of the base type: {}", e.message());
                schema_error(&format!("{facet}-valid-restriction"), message, node)
            })?;
        }
        let is_other_fixed = inherited.as_ref().is_some_and(|b| match inclusive == b.value.inclusive {
            true => b.value.is_other_fixed,
            false => b.fixed,
        });
        let bound = Some(Facet { value: Bound { value, inclusive, is_other_fixed }, fixed });
        if is_min {
            out.min = bound;
        } else {
            out.max = bound;
        }
        Ok(())
    }
}

/// The special types `xs:anySimpleType` and `xs:anyAtomicType`, which
/// user-defined simple types cannot be built from (§3.16.6.2).
pub(super) fn is_special(ty: &SchemaType) -> bool {
    matches!(ty.variety, Variety::AnySimple | Variety::Atomic(AtomicType::AnyAtomic))
}

/// Whether the definition is one of the specification, not user-defined.
pub(super) fn is_builtin(ty: &Arc<SchemaType>) -> bool {
    ty.name
        .as_ref()
        .filter(|n| n.namespace() == Some(nimloth_xdm::namespaces::XS))
        .and_then(|n| SchemaType::builtin(n.local_name()))
        .is_some_and(|b| Arc::ptr_eq(&b, ty))
}

/// The largest number of transitive members of a union type, counting every
/// use of a shared type, and how deeply they may be nested.
const MAX_MEMBERS: usize = 10_000;
const MAX_UNION_DEPTH: usize = 100;

fn check_union_size(ty: &SchemaType) -> Result<()> {
    let mut pending = vec![(ty, 0)];
    let mut seen = 0;
    while let Some((ty, depth)) = pending.pop() {
        seen += 1;
        if seen > MAX_MEMBERS || depth > MAX_UNION_DEPTH {
            return Err(Error::limit("a union type has too many members"));
        }
        match &ty.variety {
            Variety::Union(members) => pending.extend(members.iter().map(|m| (&**m, depth + 1))),
            Variety::List(item) => pending.push((item, depth + 1)),
            _ => {}
        }
    }
    Ok(())
}

/// Atomic types and unions without list members can be list items.
fn is_list_item(ty: &SchemaType) -> bool {
    match &ty.variety {
        Variety::Atomic(_) => true,
        Variety::Union(members) => members.iter().all(|m| is_list_item(m)),
        _ => false,
    }
}

/// Constraints between facets (§4.3.1.4, §4.3.2.4, §4.3.7–10, §4.3.12).
fn check_consistency(f: &Facets, base: &Facets, own: &HashSet<String>, node: &Node) -> Result<()> {
    let error = |rule: &str, message: &str| Err(schema_error(rule, message, node));
    let value = |x: &Option<Facet<u64>>| x.as_ref().map(|f| f.value);
    let (length, min, max) = (value(&f.length), value(&f.min_length), value(&f.max_length));
    // Only values from before length was given can be combined with it.
    let inherited = (value(&base.min_length), value(&base.max_length));
    if length.is_some() && ((min.is_some() && min != inherited.0) || (max.is_some() && max != inherited.1)) {
        return error("length-minLength-maxLength", "length cannot be combined with a new minLength or maxLength");
    }
    if length.is_some_and(|l| min.is_some_and(|m| m > l) || max.is_some_and(|m| m < l)) {
        return error("length-minLength-maxLength", "length is not between minLength and maxLength");
    }
    if min.zip(max).is_some_and(|(a, b)| a > b) {
        return error("minLength-less-than-equal-to-maxLength", "minLength is greater than maxLength");
    }
    if value(&f.fraction_digits).zip(value(&f.total_digits)).is_some_and(|(a, b)| a > b) {
        return error("fractionDigits-totalDigits", "fractionDigits is greater than totalDigits");
    }
    for (a, b) in [("minInclusive", "minExclusive"), ("maxInclusive", "maxExclusive")] {
        if own.contains(a) && own.contains(b) {
            return error(&format!("{a}-{b}"), &format!("{a} and {b} cannot both be given"));
        }
    }
    if let (Some(min), Some(max)) = (&f.min, &f.max) {
        let (min, max) = (&min.value, &max.value);
        let consistent = match schema_order(&min.value, &max.value) {
            // Values that cannot be compared, such as P1M and P30D, are not greater than each other.
            Some(Ordering::Less) | None => true,
            Some(Ordering::Equal) => min.inclusive == max.inclusive,
            Some(Ordering::Greater) => false,
        };
        if !consistent {
            return error("minInclusive-less-than-equal-to-maxInclusive", "the lower bound exceeds the upper bound");
        }
    }
    Ok(())
}
