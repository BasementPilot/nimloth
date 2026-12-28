//! Functions on sequences (F&O 3.1 §14.1–§14.3).

use nimloth_xdm::budget::{number_cost, pair_cost};
use nimloth_xdm::schema::{Content, Variety};
use nimloth_xdm::{AtomicValue, Error, Item, Node, NodeKind, Result, Sequence, WorkBudget};

use super::Registrar;
use super::util::{Collation, atomic_equal, collation, double_arg, integer_arg, opt_atomic, round_half_up};
use crate::context::FunctionContext;
use crate::grouping::Numbers;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("empty", &["item()*"], "xs:boolean", |_, a| Ok(Sequence::from(a[0].is_empty())));
    r.add("exists", &["item()*"], "xs:boolean", |_, a| Ok(Sequence::from(!a[0].is_empty())));
    r.add("head", &["item()*"], "item()?", |_, a| Ok(a[0].first().cloned().map(Sequence::one).unwrap_or_default()));
    r.add("tail", &["item()*"], "item()*", |ctx, a| part(ctx, &a[0], 1, usize::MAX));
    r.add("insert-before", &["item()*", "xs:integer", "item()*"], "item()*", fn_insert_before);
    r.add("remove", &["item()*", "xs:integer"], "item()*", fn_remove);
    r.add("reverse", &["item()*"], "item()*", |_, a| Ok(a[0].iter().rev().cloned().collect()));
    r.add("subsequence", &["item()*", "xs:double"], "item()*", fn_subsequence);
    r.add("subsequence", &["item()*", "xs:double", "xs:double"], "item()*", fn_subsequence);
    r.add("unordered", &["item()*"], "item()*", |_, a| Ok(a[0].clone()));
    r.add("distinct-values", &["xs:anyAtomicType*"], "xs:anyAtomicType*", fn_distinct_values);
    r.add("distinct-values", &["xs:anyAtomicType*", "xs:string"], "xs:anyAtomicType*", fn_distinct_values);
    r.add("index-of", &["xs:anyAtomicType*", "xs:anyAtomicType"], "xs:integer*", fn_index_of);
    r.add("index-of", &["xs:anyAtomicType*", "xs:anyAtomicType", "xs:string"], "xs:integer*", fn_index_of);
    r.add("deep-equal", &["item()*", "item()*"], "xs:boolean", fn_deep_equal);
    r.add("deep-equal", &["item()*", "item()*", "xs:string"], "xs:boolean", fn_deep_equal);
    r.add("zero-or-one", &["item()*"], "item()?", |_, a| {
        if a[0].len() <= 1 {
            Ok(a[0].clone())
        } else {
            Err(Error::new("FORG0003", "fn:zero-or-one called with a sequence of more than one item"))
        }
    });
    r.add("one-or-more", &["item()*"], "item()+", |_, a| {
        if a[0].is_empty() {
            Err(Error::new("FORG0004", "fn:one-or-more called with an empty sequence"))
        } else {
            Ok(a[0].clone())
        }
    });
    r.add("exactly-one", &["item()*"], "item()", |_, a| {
        if a[0].len() == 1 {
            Ok(a[0].clone())
        } else {
            Err(Error::new("FORG0005", "fn:exactly-one called with a sequence that does not contain exactly one item"))
        }
    });
}

/// Sequences of so many items are copied rather than put together from parts.
const FEW: usize = 32;

fn fn_insert_before(_: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let position = integer_arg(&a[1])?;
    let index = position.saturating_sub(1).clamp(0, a[0].len() as i128) as usize;
    // Long parts share their memory: programs insert at the start or the end again and again.
    if a[0].len() + a[2].len() <= FEW {
        let (before, after) = a[0].as_slice().split_at(index);
        let mut items = Vec::with_capacity(a[0].len() + a[2].len());
        items.extend_from_slice(before);
        items.extend(a[2].iter().cloned());
        items.extend_from_slice(after);
        return Ok(Sequence::from_vec(items));
    }
    Ok(a[0].slice(0, index).followed_by(a[2].clone()).followed_by(a[0].slice(index, usize::MAX)))
}

fn fn_remove(_: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let position = integer_arg(&a[1])?;
    let length = a[0].len();
    // The rest can share the memory, which recursive functions need.
    match usize::try_from(position) {
        Ok(1) => return Ok(a[0].slice(1, usize::MAX)),
        Ok(last) if last == length && length > 0 => return Ok(a[0].slice(0, length - 1)),
        Ok(inside) if (1..length).contains(&inside) => {}
        _ => return Ok(a[0].clone()),
    }
    Ok(a[0].iter().enumerate().filter(|(i, _)| (*i as i128) + 1 != position).map(|(_, item)| item.clone()).collect())
}

fn fn_subsequence(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let start = round_half_up(double_arg(&a[1]));
    let end = match a.get(2) {
        Some(len) => start + round_half_up(double_arg(len)),
        None => f64::INFINITY,
    };
    let (start, end) = positions(start, end);
    part(ctx, &a[0], start, end)
}

/// The items from index `start` up to `end`, with steps for those that are copied.
fn part(ctx: &mut dyn FunctionContext, items: &Sequence, start: usize, end: usize) -> Result<Sequence> {
    let part = items.slice(start, end);
    if part.len() < items.len() && part.identity().is_some() {
        ctx.budget().spend_items(part.len())?;
    }
    Ok(part)
}

/// The indexes of the positions `p` with `start <= p < end`, which are whole numbers,
/// infinite or NaN: from the first up to the second.
pub(super) fn positions(start: f64, end: f64) -> (usize, usize) {
    if start.is_nan() || end.is_nan() {
        return (0, 0);
    }
    // Numbers out of range become the nearest that there is.
    ((start - 1.0).max(0.0) as usize, (end - 1.0).max(0.0) as usize)
}

/// A hash key consistent with `values_equal_for_grouping`: values that
/// are equal always get the same key, so only values sharing a key need the
/// exact comparison. Numbers have an index of their own.
#[derive(PartialEq, Eq, Hash)]
enum GroupKey {
    Text(String),
    Boolean(bool),
    Name(Option<String>, String),
}

fn group_key(v: &AtomicValue, tz: i16, c: &Collation) -> GroupKey {
    if let (Some(s), false) = (v.as_str(), *c == Collation::Codepoint) {
        return GroupKey::Text(c.key(s).into_owned());
    }
    match v.plain() {
        AtomicValue::Boolean(b) => GroupKey::Boolean(*b),
        AtomicValue::QName(q) | AtomicValue::Notation(q) => {
            GroupKey::Name(q.namespace().map(str::to_owned), q.local_name().to_owned())
        }
        // Equal instants may be written with different timezones.
        AtomicValue::DateTime(d, _) => GroupKey::Text(d.timeline(tz).to_string()),
        AtomicValue::Duration(d, _) => GroupKey::Text(format!("{}:{}", d.months(), d.seconds())),
        other => GroupKey::Text(other.string_value()),
    }
}

fn fn_distinct_values(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let c = collation(ctx, a.get(1))?;
    let tz = ctx.implicit_timezone();
    let mut buckets: std::collections::HashMap<GroupKey, Vec<usize>> = std::collections::HashMap::new();
    let mut numbers = Numbers::default();
    let mut kept: Vec<AtomicValue> = Vec::new();
    for item in a[0].iter() {
        if let Item::Atomic(v) = item {
            if v.is_numeric() {
                match numbers.find(v) {
                    Some(_) => ctx.budget().spend(1)?,
                    None => {
                        numbers.insert(v, kept.len() as u32);
                        kept.push(v.clone());
                    }
                }
                continue;
            }
            c.charge(v.as_str().map_or(0, str::len), ctx.budget())?;
            let bucket = buckets.entry(group_key(v, tz, &c)).or_default();
            ctx.budget().spend_items(bucket.len())?;
            let mut known = false;
            for &i in bucket.iter() {
                known = known || atomic_equal(&c, &kept[i], v, tz, ctx.budget())?;
            }
            if !known {
                bucket.push(kept.len());
                kept.push(v.clone());
            }
        }
    }
    Ok(kept.into_iter().map(Item::Atomic).collect())
}

fn fn_index_of(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let c = collation(ctx, a.get(2))?;
    let tz = ctx.implicit_timezone();
    let Some(search) = opt_atomic(&a[1]) else {
        return Ok(Sequence::empty());
    };
    let mut found = Vec::new();
    if let (AtomicValue::String(search, _), Collation::Codepoint) = (search.plain(), &c) {
        let same = |v: &Item| v.as_atomic().and_then(AtomicValue::as_str).is_some_and(|s| *s == **search);
        let places = a[0].iter().enumerate().filter(|(_, v)| same(v));
        return Ok(places.map(|(i, _)| Item::Atomic(AtomicValue::from(i + 1))).collect());
    }
    for (i, v) in a[0].iter().enumerate().filter_map(|(i, item)| Some((i, item.as_atomic()?))) {
        // NaN is not equal to itself for fn:index-of (it uses `eq`).
        ctx.budget().spend(number_cost(v, search))?;
        if !v.is_nan() && atomic_equal(&c, v, search, tz, ctx.budget())? {
            found.push(Item::Atomic(AtomicValue::from(i + 1)));
        }
    }
    Ok(Sequence::from(found))
}

fn fn_deep_equal(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let c = collation(ctx, a.get(2))?;
    Ok(Sequence::from(sequences_deep_equal(
        &a[0],
        &a[1],
        &Comparison { tz: ctx.implicit_timezone(), collation: &c, budget: ctx.budget() },
    )?))
}

/// What `fn:deep-equal` compares values with.
pub(crate) struct Comparison<'a> {
    tz: i16,
    collation: &'a Collation,
    budget: &'a WorkBudget,
}

impl Comparison<'_> {
    fn atomic(&self, a: &AtomicValue, b: &AtomicValue) -> Result<bool> {
        self.budget.spend(pair_cost(a, b))?;
        atomic_equal(self.collation, a, b, self.tz, self.budget)
    }

    fn strings(&self, a: &Node, b: &Node) -> Result<bool> {
        let (a, b) = (a.string_value_within(self.budget)?, b.string_value_within(self.budget)?);
        self.collation.charge(a.len() + b.len(), self.budget)?;
        Ok(self.collation.equal(&a, &b))
    }
}

/// `fn:deep-equal` on two sequences (F&O 3.1 §14.2.3). Maps and arrays are
/// compared entry by entry; function items raise `FOTY0015`. Uses a work
/// list so deeply nested maps and arrays cannot overflow the stack.
pub(crate) fn sequences_deep_equal(a: &Sequence, b: &Sequence, c: &Comparison<'_>) -> Result<bool> {
    let mut pending = vec![(a.clone(), b.clone())];
    while let Some((x, y)) = pending.pop() {
        if x.len() != y.len() {
            return Ok(false);
        }
        for (p, q) in x.iter().zip(y.iter()) {
            c.budget.spend(1)?;
            match (p, q) {
                (Item::Atomic(m), Item::Atomic(n)) => {
                    if !c.atomic(m, n)? {
                        return Ok(false);
                    }
                }
                (Item::Node(m), Item::Node(n)) => {
                    if !nodes_deep_equal(m, n, c)? {
                        return Ok(false);
                    }
                }
                (Item::Map(m), Item::Map(n)) => {
                    if m.len() != n.len() {
                        return Ok(false);
                    }
                    for (k, v) in m.entries() {
                        c.budget.spend(1)?;
                        match n.get(k) {
                            Some(w) => pending.push((v.clone(), w.clone())),
                            None => return Ok(false),
                        }
                    }
                }
                (Item::Array(m), Item::Array(n)) => {
                    if m.len() != n.len() {
                        return Ok(false);
                    }
                    c.budget.spend_items(m.len())?;
                    pending.extend(m.members().iter().cloned().zip(n.members().iter().cloned()));
                }
                (Item::Function(_), _) | (_, Item::Function(_)) => {
                    return Err(nimloth_xdm::Error::new("FOTY0015", "fn:deep-equal cannot compare function items"));
                }
                _ => return Ok(false),
            }
        }
    }
    Ok(true)
}

fn significant_children(n: &Node) -> Vec<Node> {
    n.children().filter(|c| !matches!(c.kind(), NodeKind::Comment | NodeKind::ProcessingInstruction)).collect()
}

/// The content of an element as `fn:deep-equal` distinguishes it.
#[derive(PartialEq)]
enum ContentKind {
    Simple,
    Empty,
    ElementOnly,
    Mixed,
}

fn content_kind(n: &Node) -> ContentKind {
    if !n.document().is_typed() {
        return ContentKind::Mixed;
    }
    match n.type_annotation().map(|t| t.variety.clone()) {
        None | Some(Variety::Any | Variety::Complex(Content::Mixed)) => ContentKind::Mixed,
        Some(Variety::Complex(Content::Empty)) => ContentKind::Empty,
        Some(Variety::Complex(Content::ElementOnly)) => ContentKind::ElementOnly,
        Some(_) => ContentKind::Simple,
    }
}

fn typed_values_equal(a: &Node, b: &Node, c: &Comparison<'_>) -> Result<bool> {
    if !a.document().is_typed() && !b.document().is_typed() {
        return c.strings(a, b);
    }
    let (x, y) = (a.typed_value_within(c.budget)?, b.typed_value_within(c.budget)?);
    if x.len() != y.len() {
        return Ok(false);
    }
    for (x, y) in x.iter().zip(&y) {
        c.budget.spend(1)?;
        if !c.atomic(x, y)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Node comparison for `fn:deep-equal`, using an explicit work list so that
/// deep trees cannot overflow the call stack.
fn nodes_deep_equal(a: &Node, b: &Node, c: &Comparison<'_>) -> Result<bool> {
    let mut pending = vec![(a.clone(), b.clone())];
    while let Some((a, b)) = pending.pop() {
        c.budget.spend(1)?;
        if a.kind() != b.kind() {
            return Ok(false);
        }
        match a.kind() {
            NodeKind::Document | NodeKind::Element => {
                let (mut ca, mut cb) = (significant_children(&a), significant_children(&b));
                c.budget.spend_items(ca.len() + cb.len())?;
                if a.kind() == NodeKind::Element {
                    let kind = content_kind(&a);
                    if kind != content_kind(&b) || !element_shells_equal(&a, &b, c)? {
                        return Ok(false);
                    }
                    if kind == ContentKind::Simple {
                        if !typed_values_equal(&a, &b, c)? {
                            return Ok(false);
                        }
                        continue;
                    }
                    if kind == ContentKind::ElementOnly {
                        ca.retain(|n| n.kind() == NodeKind::Element);
                        cb.retain(|n| n.kind() == NodeKind::Element);
                    }
                }
                if ca.len() != cb.len() {
                    return Ok(false);
                }
                pending.extend(ca.into_iter().zip(cb));
            }
            NodeKind::Attribute => {
                if a.name() != b.name() || !typed_values_equal(&a, &b, c)? {
                    return Ok(false);
                }
            }
            NodeKind::ProcessingInstruction => {
                if a.name() != b.name() || !c.strings(&a, &b)? {
                    return Ok(false);
                }
            }
            // Their URIs are always compared by codepoints.
            NodeKind::Namespace => {
                if a.name() != b.name() || a.string_value_within(c.budget)? != b.string_value_within(c.budget)? {
                    return Ok(false);
                }
            }
            NodeKind::Text | NodeKind::Comment => {
                if !c.strings(&a, &b)? {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Element names and attribute sets (in any order) are equal.
fn element_shells_equal(a: &Node, b: &Node, c: &Comparison<'_>) -> Result<bool> {
    let count = b.attributes().count();
    if a.name() != b.name() || a.attributes().count() != count {
        return Ok(false);
    }
    for x in a.attributes() {
        c.budget.spend_items(count)?;
        let Some(y) = b.attributes().find(|y| x.name() == y.name()) else {
            return Ok(false);
        };
        if !typed_values_equal(&x, &y, c)? {
            return Ok(false);
        }
    }
    Ok(true)
}
