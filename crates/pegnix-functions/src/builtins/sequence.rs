//! Functions on sequences (F&O 3.1 §14.1–§14.3).

use pegnix_xdm::atomic::values_equal_for_grouping;
use pegnix_xdm::{AtomicValue, Error, Item, Node, NodeKind, Result, Sequence};

use super::Registrar;
use super::util::{check_collation, double_arg, integer_arg, opt_atomic, round_half_up};
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("empty", &["item()*"], "xs:boolean", |_, a| Ok(Sequence::from(a[0].is_empty())));
    r.add("exists", &["item()*"], "xs:boolean", |_, a| Ok(Sequence::from(!a[0].is_empty())));
    r.add("head", &["item()*"], "item()?", |_, a| Ok(a[0].first().cloned().map(Sequence::one).unwrap_or_default()));
    r.add("tail", &["item()*"], "item()*", |_, a| Ok(a[0].iter().skip(1).cloned().collect()));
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

fn fn_insert_before(_: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let position = integer_arg(&a[1])?;
    let target = a[0].as_slice();
    let index = usize::try_from(position.saturating_sub(1)).unwrap_or(0).min(target.len());
    let mut out = Vec::with_capacity(target.len() + a[2].len());
    out.extend_from_slice(&target[..index]);
    out.extend(a[2].iter().cloned());
    out.extend_from_slice(&target[index..]);
    Ok(Sequence::from_vec(out))
}

fn fn_remove(_: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let position = integer_arg(&a[1])?;
    Ok(a[0].iter().enumerate().filter(|(i, _)| (*i as i128) + 1 != position).map(|(_, item)| item.clone()).collect())
}

fn fn_subsequence(_: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let start = round_half_up(double_arg(&a[1]));
    let end = match a.get(2) {
        Some(len) => start + round_half_up(double_arg(len)),
        None => f64::INFINITY,
    };
    Ok(a[0]
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            let p = (*i + 1) as f64;
            p >= start && p < end
        })
        .map(|(_, item)| item.clone())
        .collect())
}

fn fn_distinct_values(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    check_collation(ctx, a.get(1))?;
    let mut seen: Vec<AtomicValue> = Vec::new();
    for item in a[0].iter() {
        if let Item::Atomic(v) = item {
            if !seen.iter().any(|s| values_equal_for_grouping(s, v)) {
                seen.push(v.clone());
            }
        }
    }
    Ok(seen.into_iter().map(Item::Atomic).collect())
}

fn fn_index_of(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    check_collation(ctx, a.get(2))?;
    let Some(search) = opt_atomic(&a[1]) else {
        return Ok(Sequence::empty());
    };
    Ok(a[0]
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            // NaN is not equal to itself for fn:index-of (it uses `eq`).
            item.as_atomic().is_some_and(|v| !v.is_nan() && values_equal_for_grouping(v, search))
        })
        .map(|(i, _)| Item::Atomic(AtomicValue::from(i + 1)))
        .collect())
}

fn fn_deep_equal(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    check_collation(ctx, a.get(2))?;
    Ok(Sequence::from(sequences_deep_equal(&a[0], &a[1])))
}

/// `fn:deep-equal` on two sequences (F&O 3.1 §14.2.3).
pub(crate) fn sequences_deep_equal(a: &Sequence, b: &Sequence) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| items_deep_equal(x, y))
}

fn items_deep_equal(a: &Item, b: &Item) -> bool {
    match (a, b) {
        (Item::Atomic(x), Item::Atomic(y)) => values_equal_for_grouping(x, y),
        (Item::Node(x), Item::Node(y)) => nodes_deep_equal(x, y),
        _ => false,
    }
}

fn significant_children(n: &Node) -> Vec<Node> {
    n.children().filter(|c| !matches!(c.kind(), NodeKind::Comment | NodeKind::ProcessingInstruction)).collect()
}

fn nodes_deep_equal(a: &Node, b: &Node) -> bool {
    if a.kind() != b.kind() {
        return false;
    }
    match a.kind() {
        NodeKind::Document => children_equal(a, b),
        NodeKind::Element => {
            if a.name() != b.name() {
                return false;
            }
            let attrs_a: Vec<Node> = a.attributes().collect();
            let attrs_b: Vec<Node> = b.attributes().collect();
            if attrs_a.len() != attrs_b.len() {
                return false;
            }
            let attrs_equal = attrs_a
                .iter()
                .all(|x| attrs_b.iter().any(|y| x.name() == y.name() && x.string_value() == y.string_value()));
            attrs_equal && children_equal(a, b)
        }
        NodeKind::Attribute | NodeKind::ProcessingInstruction | NodeKind::Namespace => {
            a.name() == b.name() && a.string_value() == b.string_value()
        }
        NodeKind::Text | NodeKind::Comment => a.string_value() == b.string_value(),
    }
}

fn children_equal(a: &Node, b: &Node) -> bool {
    let ca = significant_children(a);
    let cb = significant_children(b);
    ca.len() == cb.len() && ca.iter().zip(&cb).all(|(x, y)| nodes_deep_equal(x, y))
}
