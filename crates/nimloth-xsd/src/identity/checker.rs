//! Checking identity constraints while elements start and end
//! (XSD 1.1 Part 1 §3.11.4). Nothing of the document is needed later than
//! that, so that it works for documents that are not in memory. What stays are
//! the key sequences.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use nimloth_xdm::{Error, QName, Result, WorkBudget};

use super::{ConstraintKind, NameTest, Path};
use crate::model::{Components, ConstraintId, ElementId};

/// The keys of the values of those attributes whose names fit.
type Attributes<'a> = dyn Fn(&dyn Fn(&QName) -> bool) -> Result<Vec<String>> + 'a;

/// An element that starts, as far as it matters.
pub(crate) struct Start<'a, P> {
    /// Its declaration, if that has constraints.
    pub declaration: Option<ElementId>,
    pub name: &'a QName,
    pub place: &'a dyn Fn() -> P,
    /// Whether it was not validated.
    pub skipped: bool,
    /// Whether it has simple content.
    pub simple: bool,
    pub nilled: bool,
    pub nillable: bool,
    /// Whether something in it is known not to be valid.
    pub damaged: bool,
    /// The keys of the validated attributes with such names, in their order.
    pub attributes: &'a Attributes<'a>,
}

/// A constraint that is not satisfied.
pub(crate) struct Problem<P> {
    pub rule: &'static str,
    pub message: String,
    pub place: P,
}

/// The key sequences known at an element, for each constraint that a
/// keyref refers to, with the number of the node each one identifies.
type Tables = HashMap<u32, HashMap<String, u64>>;

/// What a field has selected so far.
#[derive(Clone, Default)]
struct Field {
    /// Whether there is a node. Nilled elements have no value, but they count.
    selected: bool,
    value: Option<String>,
    /// The depth of the selected element whose value is not known yet.
    waiting: Option<usize>,
    /// Whether there is more than one value, or one that is not simple.
    bad: bool,
    /// How many of the nodes are nillable.
    nillable: usize,
}

/// An open element that a selector has selected.
#[derive(Clone)]
struct Target<P> {
    depth: usize,
    number: u64,
    place: P,
    fields: Vec<Field>,
}

/// What is known for one constraint of an open element.
#[derive(Clone)]
struct Keys<P> {
    id: ConstraintId,
    /// How far below of its target a field can select something.
    reach: usize,
    targets: Vec<Target<P>>,
    /// For `unique` and `key`.
    known: HashMap<String, (u64, P)>,
    /// For `keyref`.
    references: Vec<(u64, String, P)>,
    /// Problems with the number of the node, those of fields first.
    problems: Vec<(bool, u64, &'static str, String, P)>,
}

/// An open element whose declaration has constraints.
#[derive(Clone)]
struct Scope<P> {
    depth: usize,
    constraints: Vec<Keys<P>>,
}

/// The tables that the children of an open element handed up.
#[derive(Clone)]
struct Collected {
    depth: usize,
    tables: Tables,
    /// Key sequences that identify different nodes in several children
    /// (§3.11.5).
    dropped: Vec<(u32, String)>,
}

impl Collected {
    fn add(&mut self, other: Tables) {
        for (constraint, entries) in other {
            let known = match self.tables.entry(constraint) {
                Entry::Vacant(e) => {
                    e.insert(entries);
                    continue;
                }
                Entry::Occupied(e) => e.into_mut(),
            };
            for (key, node) in entries {
                match known.get(&key) {
                    Some(n) if *n != node => self.dropped.push((constraint, key)),
                    Some(_) => {}
                    None => {
                        known.insert(key, node);
                    }
                }
            }
        }
    }

    fn finish(mut self) -> Tables {
        for (constraint, key) in self.dropped {
            if let Some(entries) = self.tables.get_mut(&constraint) {
                entries.remove(&key);
            }
        }
        self.tables
    }
}

/// Follows a document. `P` says where a node is.
#[derive(Clone)]
pub(crate) struct Checker<P> {
    /// The names of the open elements.
    names: Vec<QName>,
    /// How many elements there were.
    count: u64,
    scopes: Vec<Scope<P>>,
    collected: Vec<Collected>,
    /// The constraints that a keyref refers to.
    referenced: HashSet<u32>,
    /// Constraints with nodes whose key sequence is not known.
    incomplete: HashSet<u32>,
    /// Whether keys may be missing because the declaration or type of elements
    /// is not known.
    unassessed: bool,
}

impl<P: Clone> Checker<P> {
    pub fn new(schema: &Components, unassessed: bool) -> Self {
        let referenced = schema.constraints.iter().filter_map(|c| match c.kind {
            ConstraintKind::Keyref(id) => Some(id.0),
            _ => None,
        });
        Self {
            names: Vec::new(),
            count: 0,
            scopes: Vec::new(),
            collected: Vec::new(),
            referenced: referenced.collect(),
            incomplete: HashSet::new(),
            unassessed,
        }
    }

    pub fn start(&mut self, schema: &Components, start: &Start<'_, P>, budget: &WorkBudget) -> Result<()> {
        self.names.push(start.name.clone());
        self.count += 1;
        let depth = self.names.len();
        if let Some(declaration) = start.declaration {
            let mut constraints = Vec::new();
            for id in &schema.element(declaration).constraints {
                constraints.push(Keys::new(schema, *id)?);
            }
            self.scopes.push(Scope { depth, constraints });
        }
        for scope in &mut self.scopes {
            for keys in &mut scope.constraints {
                let constraint = schema.constraints.get(keys.id.index()).ok_or_else(unknown)?;
                budget.spend_items(constraint.selector.len())?;
                if !start.skipped && constraint.selector.iter().any(|p| p.reaches(&self.names, scope.depth)) {
                    if start.damaged {
                        self.incomplete.insert(keys.id.0);
                    } else {
                        budget.spend_items(constraint.fields.len())?;
                        let (number, place) = (self.count, (start.place)());
                        let fields = vec![Field::default(); constraint.fields.len()];
                        keys.targets.push(Target { depth, number, place, fields });
                    }
                }
                for target in keys.near(depth) {
                    for (paths, field) in constraint.fields.iter().zip(&mut target.fields).filter(|(_, f)| !f.bad) {
                        budget.spend_items(paths.len())?;
                        select(paths, field, start, &self.names, target.depth)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// The innermost element ends. `key` gives its value, if it is simple.
    pub fn end(
        &mut self,
        schema: &Components,
        key: &mut dyn FnMut() -> Result<String>,
        budget: &WorkBudget,
    ) -> Result<Vec<Problem<P>>> {
        let depth = self.names.len();
        self.names.pop();
        let mut value: Option<String> = None;
        for keys in self.scopes.iter_mut().flat_map(|s| &mut s.constraints) {
            let fields = keys.near(depth).flat_map(|t| &mut t.fields);
            for field in fields.filter(|f| f.waiting == Some(depth)) {
                field.waiting = None;
                if !field.bad {
                    let value = match &value {
                        Some(v) => v,
                        None => value.insert(key()?),
                    };
                    field.value = Some(value.clone());
                }
            }
            while let Some(target) = keys.targets.pop_if_at(depth) {
                budget.spend_items(target.fields.len())?;
                keys.add(schema, target, self.unassessed)?;
            }
        }
        let mut tables = match self.collected.pop_if_at(depth) {
            Some(collected) => collected.finish(),
            None => Tables::new(),
        };
        let mut problems = Vec::new();
        if let Some(scope) = self.scopes.pop_if_at(depth) {
            self.close(schema, scope, &mut tables, &mut problems, budget)?;
        }
        if !tables.is_empty() && !self.scopes.is_empty() {
            if self.collected.last().is_none_or(|c| c.depth != depth - 1) {
                self.collected.push(Collected { depth: depth - 1, tables, dropped: Vec::new() });
            } else if let Some(above) = self.collected.last_mut() {
                budget.spend_items(tables.values().map(HashMap::len).sum())?;
                above.add(tables);
            }
        }
        Ok(problems)
    }

    /// Identity-constraint Satisfied (§3.11.4), for an element that ends.
    fn close(
        &mut self,
        schema: &Components,
        scope: Scope<P>,
        tables: &mut Tables,
        problems: &mut Vec<Problem<P>>,
        budget: &WorkBudget,
    ) -> Result<()> {
        let mut references = Vec::new();
        for mut keys in scope.constraints {
            keys.problems.sort_by_key(|(after, number, ..)| (*after, *number));
            let found = keys.problems.into_iter();
            problems.extend(found.map(|(_, _, rule, message, place)| Problem { rule, message, place }));
            if self.referenced.contains(&keys.id.0) {
                budget.spend_items(keys.known.len())?;
                let own = keys.known.into_iter().map(|(key, (number, _))| (key, number));
                // These take precedence.
                tables.entry(keys.id.0).or_default().extend(own);
            }
            references.push((keys.id, keys.references));
        }
        for (id, mut values) in references {
            let constraint = schema.constraints.get(id.index()).ok_or_else(unknown)?;
            let ConstraintKind::Keyref(key) = constraint.kind else { continue };
            if self.unassessed || self.incomplete.contains(&key.0) {
                continue;
            }
            budget.spend_items(values.len())?;
            values.sort_by_key(|(number, ..)| *number);
            for (_, value, place) in values {
                if !tables.get(&key.0).is_some_and(|t| t.contains_key(&value)) {
                    let message = format!("no key matches the reference {}", constraint.name.readable());
                    problems.push(Problem { rule: "cvc-identity-constraint.4.3", message, place });
                }
            }
        }
        Ok(())
    }
}

/// What belongs to an open element.
trait AtDepth {
    fn depth(&self) -> usize;
}

impl<P> AtDepth for Target<P> {
    fn depth(&self) -> usize {
        self.depth
    }
}

impl<P> AtDepth for Scope<P> {
    fn depth(&self) -> usize {
        self.depth
    }
}

impl AtDepth for Collected {
    fn depth(&self) -> usize {
        self.depth
    }
}

/// Lists of them have the innermost ones last.
trait Stack<T> {
    fn pop_if_at(&mut self, depth: usize) -> Option<T>;
}

impl<T: AtDepth> Stack<T> for Vec<T> {
    fn pop_if_at(&mut self, depth: usize) -> Option<T> {
        if self.last().is_some_and(|last| last.depth() == depth) { self.pop() } else { None }
    }
}

impl<P: Clone> Keys<P> {
    fn new(schema: &Components, id: ConstraintId) -> Result<Self> {
        let constraint = schema.constraints.get(id.index()).ok_or_else(unknown)?;
        let steps = constraint.fields.iter().flatten().map(|p| if p.descendants { usize::MAX } else { p.steps.len() });
        let reach = steps.max().unwrap_or(0);
        let (known, references, problems, targets) = (HashMap::new(), Vec::new(), Vec::new(), Vec::new());
        Ok(Self { id, reach, targets, known, references, problems })
    }

    /// The targets with a field that can select a node at this depth.
    fn near(&mut self, depth: usize) -> impl Iterator<Item = &mut Target<P>> {
        let first = depth.saturating_sub(self.reach);
        self.targets.iter_mut().rev().take_while(move |t| t.depth >= first)
    }

    /// Adds the key sequence of a node, if it has one.
    fn add(&mut self, schema: &Components, target: Target<P>, unassessed: bool) -> Result<()> {
        let constraint = schema.constraints.get(self.id.index()).ok_or_else(unknown)?;
        let is_key = constraint.kind == ConstraintKind::Key;
        let Target { number, place, fields, .. } = target;
        let mut problem = |rule: &'static str, message: String| {
            self.problems.push((false, number, rule, message, place.clone()));
        };
        let mut sequence = String::new();
        // A later field can still select more than one node, which is wrong whatever the others select (§3.11.4).
        let mut is_complete = true;
        for (i, field) in fields.into_iter().enumerate() {
            let name = || constraint.name.readable();
            for _ in 0..if is_key { field.nillable } else { 0 } {
                let message = format!("field {} of the key {} selects a nillable element", i + 1, name());
                problem("cvc-identity-constraint.4.2.3", message);
            }
            if field.bad {
                if !unassessed {
                    let message = format!("field {} of {} does not select a single simple value", i + 1, name());
                    problem("cvc-identity-constraint.3", message);
                }
                return Ok(());
            }
            match field.value {
                Some(value) if is_complete => sequence.push_str(&format!("{}:{value}", value.len())),
                Some(_) => {}
                None => {
                    if is_key && !unassessed && is_complete {
                        let message = format!("field {} of the key {} has no value", i + 1, name());
                        problem("cvc-identity-constraint.4.2.1", message);
                    }
                    is_complete = false;
                }
            }
        }
        if !is_complete {
            return Ok(());
        }
        if matches!(constraint.kind, ConstraintKind::Keyref(_)) {
            self.references.push((number, sequence, place));
            return Ok(());
        }
        match self.known.entry(sequence) {
            Entry::Vacant(e) => {
                e.insert((number, place));
            }
            Entry::Occupied(mut e) => {
                // Elements end in another order than they start.
                let second = if e.get().0 > number { e.insert((number, place)) } else { (number, place) };
                let message = format!("two nodes have the same values for {}", constraint.name.readable());
                self.problems.push((true, second.0, "cvc-identity-constraint.4", message, second.1));
            }
        }
        Ok(())
    }
}

/// Notes what a field selects of the element that starts. `names` are those of
/// the open elements with it, `base` is the depth of the node that the field
/// belongs to.
fn select<P>(paths: &[Path], field: &mut Field, start: &Start<'_, P>, names: &[QName], base: usize) -> Result<()> {
    if !start.skipped && paths.iter().any(|p| p.attribute.is_none() && p.reaches(names, base)) {
        if !start.simple || std::mem::replace(&mut field.selected, true) {
            field.bad = true;
            return Ok(());
        }
        field.nillable += usize::from(start.nillable);
        if !start.nilled {
            field.waiting = Some(names.len());
        }
    }
    let tests: Vec<&NameTest> =
        paths.iter().filter(|p| p.attribute.is_some() && p.reaches(names, base)).flat_map(|p| &p.attribute).collect();
    if tests.is_empty() {
        return Ok(());
    }
    for key in (start.attributes)(&|name| tests.iter().any(|t| t.matches(name)))? {
        if std::mem::replace(&mut field.selected, true) {
            field.bad = true;
            return Ok(());
        }
        field.value = Some(key);
    }
    Ok(())
}

impl Path {
    /// Whether the steps lead from the element at depth `base` to the innermost
    /// one of the open elements with these names.
    fn reaches(&self, names: &[QName], base: usize) -> bool {
        let Some(between) = names.len().checked_sub(base) else { return false };
        let count = self.steps.len();
        if count > between || (count < between && !self.descendants) {
            return false;
        }
        self.steps.iter().rev().zip(names.iter().rev()).all(|(step, name)| step.matches(name))
    }
}

fn unknown() -> Error {
    Error::limit("an identity constraint that is not in the schema")
}
