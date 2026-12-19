//! Higher-order functions (F&O 3.1 §16.2) and `fn:sort` (§14.2.4).

use std::cmp::Ordering;

use nimloth_xdm::atomic::compare;
use nimloth_xdm::budget::atomic_cost;
use nimloth_xdm::{AtomicValue, Error, Item, Result, Sequence, WorkBudget, XdmArray};

use super::Registrar;
use super::util::{Collation, atomize, collation, integer_arg, opt_atomic};
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    // The result of function-lookup depends on the focus (for
    // focus-dependent functions), so it is never constant-folded.
    r.add_focus("function-lookup", &["xs:QName", "xs:integer"], "function(*)?", |ctx, a| {
        let Some(AtomicValue::QName(name)) = opt_atomic(&a[0]) else {
            return Ok(Sequence::empty());
        };
        let Ok(arity) = usize::try_from(integer_arg(&a[1])?) else {
            return Ok(Sequence::empty());
        };
        Ok(ctx.lookup_function(&name.clone(), arity)?.map(Sequence::one).unwrap_or_default())
    });
    r.add("function-name", &["function(*)"], "xs:QName?", |_, a| {
        Ok(match a[0].first() {
            Some(Item::Function(f)) => f.name().map(|n| Sequence::from(AtomicValue::QName(n))).unwrap_or_default(),
            _ => Sequence::empty(),
        })
    });
    r.add("function-arity", &["function(*)"], "xs:integer", |_, a| {
        let arity = match a[0].first() {
            Some(Item::Function(f)) => f.arity(),
            _ => 1,
        };
        Ok(Sequence::from(AtomicValue::from(arity)))
    });
    r.add("for-each", &["item()*", "function(item()) as item()*"], "item()*", |ctx, a| {
        let f = function_arg(&a[1])?;
        let mut out = Vec::new();
        for item in a[0].iter() {
            out.extend(ctx.call_function(&f, vec![Sequence::one(item.clone())])?.iter().cloned());
            ctx.limits().check_sequence_length(out.len())?;
        }
        Ok(Sequence::from_vec(out))
    });
    r.add("filter", &["item()*", "function(item()) as xs:boolean"], "item()*", |ctx, a| {
        let f = function_arg(&a[1])?;
        let mut out = Vec::new();
        for item in a[0].iter() {
            if boolean_result(&ctx.call_function(&f, vec![Sequence::one(item.clone())])?)? {
                out.push(item.clone());
            }
        }
        Ok(Sequence::from_vec(out))
    });
    r.add("fold-left", &["item()*", "item()*", "function(item()*, item()) as item()*"], "item()*", |ctx, a| {
        let f = function_arg(&a[2])?;
        let mut acc = a[1].clone();
        for item in a[0].iter() {
            acc = ctx.call_function(&f, vec![acc, Sequence::one(item.clone())])?;
        }
        Ok(acc)
    });
    r.add("fold-right", &["item()*", "item()*", "function(item(), item()*) as item()*"], "item()*", |ctx, a| {
        let f = function_arg(&a[2])?;
        let mut acc = a[1].clone();
        for item in a[0].iter().rev() {
            acc = ctx.call_function(&f, vec![Sequence::one(item.clone()), acc])?;
        }
        Ok(acc)
    });
    r.add("for-each-pair", &["item()*", "item()*", "function(item(), item()) as item()*"], "item()*", |ctx, a| {
        let f = function_arg(&a[2])?;
        let mut out = Vec::new();
        for (x, y) in a[0].iter().zip(a[1].iter()) {
            out.extend(
                ctx.call_function(&f, vec![Sequence::one(x.clone()), Sequence::one(y.clone())])?.iter().cloned(),
            );
            ctx.limits().check_sequence_length(out.len())?;
        }
        Ok(Sequence::from_vec(out))
    });
    r.add("sort", &["item()*"], "item()*", |ctx, a| sort_items(ctx, a[0].to_vec(), None, None).map(Sequence::from_vec));
    r.add("sort", &["item()*", "xs:string?"], "item()*", |ctx, a| {
        sort_items(ctx, a[0].to_vec(), a.get(1), None).map(Sequence::from_vec)
    });
    r.add("sort", &["item()*", "xs:string?", "function(item()) as xs:anyAtomicType*"], "item()*", |ctx, a| {
        let key = function_arg(&a[2])?;
        sort_items(ctx, a[0].to_vec(), a.get(1), Some(&key)).map(Sequence::from_vec)
    });
    r.add("apply", &["function(*)", "array(*)"], "item()*", |ctx, a| {
        let f = function_arg(&a[0])?;
        let Some(Item::Array(args)) = a[1].first() else {
            return Err(Error::new("XPTY0004", "fn:apply requires an array of arguments"));
        };
        let arity = match &f {
            Item::Function(func) => func.arity(),
            _ => 1,
        };
        if arity != args.len() {
            return Err(Error::new(
                "FOAP0001",
                format!("fn:apply: the function has arity {arity} but the array has {} members", args.len()),
            ));
        }
        ctx.call_function(&f, args.members().to_vec())
    });
}

/// The single function item of a converted `function(...)` argument.
pub(super) fn function_arg(arg: &Sequence) -> Result<Item> {
    match arg.first() {
        Some(item) if item.is_function() => Ok(item.clone()),
        _ => Err(Error::new("XPTY0004", "expected a function item")),
    }
}

/// The value of a predicate function: exactly one xs:boolean.
pub(super) fn boolean_result(value: &Sequence) -> Result<bool> {
    match value.as_slice() {
        [Item::Atomic(a)] if matches!(a.plain(), AtomicValue::Boolean(_)) => {
            Ok(matches!(a.plain(), AtomicValue::Boolean(true)))
        }
        _ => Err(Error::new("XPTY0004", "a filter function must return a single xs:boolean")),
    }
}

/// Replaces the strings of a sort key by their keys under the collation, so
/// that comparing these by code point compares the strings.
fn collation_keys(values: Vec<AtomicValue>, c: &Collation, budget: &WorkBudget) -> Result<Vec<AtomicValue>> {
    if *c == Collation::Codepoint {
        return Ok(values);
    }
    let key = |v: AtomicValue| match v.as_str() {
        Some(s) => {
            c.charge(s.len(), budget)?;
            Ok(AtomicValue::from(c.key(s).into_owned()))
        }
        None => Ok(v),
    };
    values.into_iter().map(key).collect()
}

/// Orders two sort keys (sequences of atomic values, with the strings as
/// [`collation_keys`] gives them) as F&O §14.2.4 prescribes: item by item,
/// NaN before other values, shorter first.
fn compare_keys(a: &[AtomicValue], b: &[AtomicValue], tz: i16, budget: &WorkBudget) -> Result<Ordering> {
    budget.spend(1)?;
    for (x, y) in a.iter().zip(b) {
        budget.spend(1 + atomic_cost(x).min(atomic_cost(y)))?;
        let ordering = match (x.is_nan(), y.is_nan()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => match (x.as_str(), y.as_str()) {
                (Some(s), Some(t)) => s.cmp(t),
                _ => match compare(x, y, tz)? {
                    Some(o) => o,
                    None => {
                        return Err(Error::new(
                            "XPTY0004",
                            format!(
                                "sort keys of types xs:{} and xs:{} are not ordered",
                                x.atomic_type().local_name(),
                                y.atomic_type().local_name()
                            ),
                        ));
                    }
                },
            },
        };
        if ordering != Ordering::Equal {
            return Ok(ordering);
        }
    }
    Ok(a.len().cmp(&b.len()))
}

/// Stable sort of `items` by their keys (`fn:data` when no key function).
pub(super) fn sort_items(
    ctx: &mut dyn FunctionContext,
    items: Vec<Item>,
    collation_arg: Option<&Sequence>,
    key: Option<&Item>,
) -> Result<Vec<Item>> {
    let c = match collation_arg {
        Some(arg) if !arg.is_empty() => collation(ctx, Some(arg))?,
        _ => collation(ctx, None)?,
    };
    let tz = ctx.implicit_timezone();
    let mut keyed = Vec::with_capacity(items.len());
    for item in items {
        let k = match key {
            Some(f) => {
                let value = ctx.call_function(f, vec![Sequence::one(item.clone())])?;
                atomize(ctx, &value)?
            }
            None => atomize(ctx, &Sequence::one(item.clone()))?,
        };
        keyed.push((collation_keys(k, &c, ctx.budget())?, item));
    }
    let sorted =
        merge_sort(keyed, &mut |a: &Vec<AtomicValue>, b: &Vec<AtomicValue>| compare_keys(a, b, tz, ctx.budget()))?;
    Ok(sorted.into_iter().map(|(_, item)| item).collect())
}

/// Sorts array members (each member is one sort unit).
pub(super) fn sort_members(
    ctx: &mut dyn FunctionContext,
    array: &XdmArray,
    collation_arg: Option<&Sequence>,
    key: Option<&Item>,
) -> Result<XdmArray> {
    let c = match collation_arg {
        Some(arg) if !arg.is_empty() => collation(ctx, Some(arg))?,
        _ => collation(ctx, None)?,
    };
    let tz = ctx.implicit_timezone();
    let mut keyed = Vec::with_capacity(array.len());
    for member in array.members() {
        let k = match key {
            Some(f) => {
                let value = ctx.call_function(f, vec![member.clone()])?;
                atomize(ctx, &value)?
            }
            None => atomize(ctx, member)?,
        };
        keyed.push((collation_keys(k, &c, ctx.budget())?, member.clone()));
    }
    let sorted =
        merge_sort(keyed, &mut |a: &Vec<AtomicValue>, b: &Vec<AtomicValue>| compare_keys(a, b, tz, ctx.budget()))?;
    Ok(XdmArray::new(sorted.into_iter().map(|(_, m)| m).collect()))
}

/// A stable bottom-up merge sort with a fallible comparator. (The standard
/// library sorts may panic when a comparator is not a total order, which
/// cannot be ruled out for error-raising comparisons.)
///
/// # Errors
///
/// The first error of the comparator.
pub fn merge_sort<K, V>(
    items: Vec<(K, V)>,
    compare: &mut dyn FnMut(&K, &K) -> Result<Ordering>,
) -> Result<Vec<(K, V)>> {
    // Only the places of the items are moved until their order is known.
    let mut order: Vec<usize> = (0..items.len()).collect();
    let mut merged = Vec::with_capacity(items.len());
    let mut length = 1;
    while length < items.len() {
        merged.clear();
        for pair in order.chunks(2 * length) {
            let (left, right) = pair.split_at(length.min(pair.len()));
            merge(left, right, &mut merged, &mut |a, b| match (items.get(a), items.get(b)) {
                (Some(a), Some(b)) => compare(&a.0, &b.0),
                _ => Ok(Ordering::Equal),
            })?;
        }
        std::mem::swap(&mut order, &mut merged);
        length *= 2;
    }
    let mut items: Vec<Option<(K, V)>> = items.into_iter().map(Some).collect();
    Ok(order.into_iter().filter_map(|place| items.get_mut(place)?.take()).collect())
}

fn merge(
    mut left: &[usize],
    mut right: &[usize],
    out: &mut Vec<usize>,
    compare: &mut dyn FnMut(usize, usize) -> Result<Ordering>,
) -> Result<()> {
    while let (Some((a, others)), Some((b, rest))) = (left.split_first(), right.split_first()) {
        if compare(*b, *a)? == Ordering::Less {
            out.push(*b);
            right = rest;
        } else {
            out.push(*a);
            left = others;
        }
    }
    out.extend_from_slice(left);
    out.extend_from_slice(right);
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn merge_sort_is_stable() {
        for count in [0_usize, 1, 2, 3, 5, 8, 13, 100] {
            let items: Vec<(usize, usize)> = (0..count).map(|i| (i * 7 % 5, i)).collect();
            let mut expected = items.clone();
            expected.sort_by_key(|(key, _)| *key);
            assert_eq!(merge_sort(items, &mut |a, b| Ok(a.cmp(b))).unwrap(), expected);
        }
        let fails = merge_sort(vec![(1, ()), (2, ())], &mut |_, _| Err(Error::new("XPTY0004", "no order")));
        assert!(fails.unwrap_err().is("XPTY0004"));
    }
}
