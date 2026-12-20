//! Which of many template rules can match a node. Stylesheets often have many rules for the same
//! elements that differ in a condition, such as `field[@type = 'date']`. They are found by what the
//! node has, and only these are tested (ADR 0029).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use nimloth_xdm::atomic::cast_from_str;
use nimloth_xdm::node::Axis;
use nimloth_xdm::{AtomicType, AtomicValue, Node, QName, Result, WorkBudget};
use nimloth_xpath::{Requirement, Subject};

use crate::ir::{Pattern, Predicate, Rule, Xp};

/// From how many rules with the same kind of condition on an index is worth its price.
const MIN_RULES: usize = 4;

/// How many parts of a node are looked at.
const MAX_SUBJECTS: usize = 32;

/// The places of rules in their mode, the best first.
#[derive(Clone, Debug, Default)]
pub(crate) struct RuleList {
    all: Vec<usize>,
    index: Option<Arc<Index>>,
}

#[derive(Debug, Default)]
struct Index {
    /// Rules without such a condition.
    others: Vec<usize>,
    values: Vec<ByValue>,
    /// By the name of an attribute or child that there must be.
    attributes: HashMap<QName, Vec<usize>>,
    children: HashMap<QName, Vec<usize>>,
}

/// Rules that compare the same part of a node.
#[derive(Debug)]
struct ByValue {
    subject: Subject,
    strings: HashMap<Arc<str>, Vec<usize>>,
    /// By the bits of doubles, as untyped values are compared with any number as such.
    numbers: HashMap<u64, Vec<usize>>,
}

/// A number as a key. Both zeros are equal, and there is none for NaN, which is equal to nothing.
fn number_key(value: f64) -> Option<u64> {
    (!value.is_nan()).then(|| (value + 0.0).to_bits())
}

/// The conditions that a node that matches the pattern satisfies.
fn conditions(pattern: &Pattern) -> &[Predicate] {
    match pattern {
        Pattern::Item(predicates) | Pattern::Filter(_, predicates) => predicates,
        Pattern::Step(step) => &step.predicates,
        Pattern::Path(_, last) => conditions(last),
        _ => &[],
    }
}

fn requirements(pattern: &Pattern) -> Vec<Requirement> {
    let mut found = Vec::new();
    for predicate in conditions(pattern).iter().filter(|p| !p.positional) {
        if let Xp::Expression(expression, ..) = &predicate.expression {
            found.extend(expression.requirements());
        }
    }
    found
}

/// Rules that compare the same, and with what.
struct Group {
    subject: Subject,
    rules: Vec<(usize, Vec<AtomicValue>)>,
    /// How many values there are in the conditions, also of rules that are in other groups.
    different: HashSet<String>,
}

/// The groups that each rule could be in.
type Choices = Vec<(usize, Vec<(usize, Vec<AtomicValue>)>)>;

/// The group for a subject, unless there are too many.
fn group_of(groups: &mut Vec<Group>, subject: Subject) -> Option<usize> {
    if let Some(known) = groups.iter().position(|group| group.subject == subject) {
        return Some(known);
    }
    if groups.len() == MAX_SUBJECTS {
        return None;
    }
    groups.push(Group { subject, rules: Vec::new(), different: HashSet::new() });
    Some(groups.len() - 1)
}

impl RuleList {
    /// A list of rules, which are given by their places in `rules`.
    pub fn new(all: Vec<usize>, rules: &[Rule]) -> RuleList {
        let index = if all.len() < MIN_RULES { None } else { Index::new(&all, rules).map(Arc::new) };
        RuleList { all, index }
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The rules that can match a node, in their order. `found` has room for them.
    pub fn candidates<'l>(
        &'l self,
        node: Option<&Node>,
        found: &'l mut Vec<usize>,
        budget: &WorkBudget,
    ) -> Result<&'l [usize]> {
        // Nodes with a type can be equal to other values than those of their text.
        let (Some(index), Some(node)) = (&self.index, node.filter(|n| !n.document().is_typed())) else {
            return Ok(&self.all);
        };
        index.find(node, found, budget)?;
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }
}

impl Index {
    fn new(all: &[usize], rules: &[Rule]) -> Option<Index> {
        let mut index = Index::default();
        let mut groups: Vec<Group> = Vec::new();
        let mut choices: Choices = Vec::new();
        for place in all {
            let (mut values_of, mut name_of) = (Vec::new(), None);
            for requirement in rules.get(*place).map(|rule| requirements(&rule.pattern)).unwrap_or_default() {
                match requirement {
                    Requirement::Value(subject, values) => {
                        let Some(number) = group_of(&mut groups, subject) else { continue };
                        if let Some(group) = groups.get_mut(number) {
                            group.different.extend(values.iter().map(AtomicValue::string_value));
                        }
                        values_of.push((number, values));
                    }
                    Requirement::Node(axis, name) => name_of = name_of.or(Some((axis, name))),
                }
            }
            match name_of {
                // Values say more than names.
                _ if !values_of.is_empty() => choices.push((*place, values_of)),
                Some((Axis::Attribute, name)) => index.attributes.entry(name).or_default().push(*place),
                Some((_, name)) => index.children.entry(name).or_default().push(*place),
                None => index.others.push(*place),
            }
        }
        // Where several values are compared, the one that tells most rules from each other counts.
        for (place, values_of) in choices {
            let different = |number: usize| groups.get(number).map_or(0, |group| group.different.len());
            if let Some((number, values)) = values_of.into_iter().rev().max_by_key(|(number, _)| different(*number)) {
                if let Some(group) = groups.get_mut(number) {
                    group.rules.push((place, values));
                }
            }
        }
        for Group { subject, rules, .. } in groups {
            if rules.len() < MIN_RULES {
                index.others.extend(rules.iter().map(|(place, _)| *place));
            } else {
                index.values.push(ByValue::new(subject, rules));
            }
        }
        for named in [&mut index.attributes, &mut index.children] {
            if named.len() < MIN_RULES {
                index.others.extend(named.drain().flat_map(|(_, places)| places));
            }
        }
        let is_of_use = !(index.values.is_empty() && index.attributes.is_empty() && index.children.is_empty());
        is_of_use.then_some(index)
    }

    fn find(&self, node: &Node, found: &mut Vec<usize>, budget: &WorkBudget) -> Result<()> {
        found.extend_from_slice(&self.others);
        for group in &self.values {
            group.subject.visit(node, budget, &mut |value| group.find(value, found))?;
        }
        for (axis, named) in [(Axis::Attribute, &self.attributes), (Axis::Child, &self.children)] {
            if named.is_empty() {
                continue;
            }
            for other in node.axis_within(axis, budget)? {
                budget.spend(1)?;
                // Processing instructions have names too.
                if other.kind() == axis.principal_node_kind() {
                    found.extend(other.name().and_then(|name| named.get(name)).into_iter().flatten());
                }
            }
        }
        Ok(())
    }
}

impl ByValue {
    fn new(subject: Subject, rules: Vec<(usize, Vec<AtomicValue>)>) -> ByValue {
        let mut group = ByValue { subject, strings: HashMap::new(), numbers: HashMap::new() };
        for (place, values) in rules {
            for value in values {
                if let Some(text) = value.as_str() {
                    group.strings.entry(text.into()).or_default().push(place);
                } else if let Some(key) = value.to_f64().and_then(number_key) {
                    group.numbers.entry(key).or_default().push(place);
                }
            }
        }
        group
    }

    fn find(&self, value: &str, found: &mut Vec<usize>) {
        found.extend(self.strings.get(value).into_iter().flatten());
        if !self.numbers.is_empty() {
            let number = cast_from_str(value, AtomicType::Double).ok().and_then(|number| number.to_f64());
            found.extend(number.and_then(number_key).and_then(|key| self.numbers.get(&key)).into_iter().flatten());
        }
    }
}
