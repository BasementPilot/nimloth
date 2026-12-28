//! Functions on maps (F&O 3.1 §17.1).

use nimloth_xdm::budget::digits_cost;
use nimloth_xdm::{AtomicValue, Error, Item, Result, Sequence, XdmArray, XdmMap};

use super::Registrar;
use super::hof::function_arg;
use super::util::{opt_atomic, string_arg};
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("map:merge", &["map(*)*"], "map(*)", |ctx, a| merge(ctx, &a[0], Duplicates::UseFirst));
    r.add("map:merge", &["map(*)*", "map(*)"], "map(*)", |ctx, a| merge(ctx, &a[0], duplicates_option(ctx, &a[1])?));
    r.add("map:size", &["map(*)"], "xs:integer", |_, a| Ok(Sequence::from(AtomicValue::from(map_arg(&a[0])?.len()))));
    r.add("map:keys", &["map(*)"], "xs:anyAtomicType*", |_, a| {
        Ok(map_arg(&a[0])?.entries().map(|(k, _)| Item::Atomic(k.clone())).collect())
    });
    r.add("map:contains", &["map(*)", "xs:anyAtomicType"], "xs:boolean", |_, a| {
        Ok(Sequence::from(map_arg(&a[0])?.contains(key_arg(&a[1])?)))
    });
    r.add("map:get", &["map(*)", "xs:anyAtomicType"], "item()*", |_, a| {
        Ok(map_arg(&a[0])?.get(key_arg(&a[1])?).cloned().unwrap_or_default())
    });
    r.add("map:find", &["item()*", "xs:anyAtomicType"], "array(*)", |ctx, a| find(ctx, &a[0], key_arg(&a[1])?));
    r.add("map:put", &["map(*)", "xs:anyAtomicType", "item()*"], "map(*)", |_, a| {
        let mut map = map_arg(&a[0])?.clone();
        map.insert(key_arg(&a[1])?.clone(), a[2].clone());
        Ok(Sequence::one(Item::Map(map)))
    });
    r.add("map:entry", &["xs:anyAtomicType", "item()*"], "map(*)", |_, a| {
        let mut map = XdmMap::new();
        map.insert(key_arg(&a[0])?.clone(), a[1].clone());
        Ok(Sequence::one(Item::Map(map)))
    });
    r.add("map:remove", &["map(*)", "xs:anyAtomicType*"], "map(*)", |_, a| {
        let keys: Vec<AtomicValue> = a[1].iter().filter_map(|i| i.as_atomic().cloned()).collect();
        Ok(Sequence::one(Item::Map(map_arg(&a[0])?.without(&keys))))
    });
    r.add("map:for-each", &["map(*)", "function(xs:anyAtomicType, item()*) as item()*"], "item()*", fn_for_each);
}

pub(super) fn map_arg(arg: &Sequence) -> Result<&XdmMap> {
    match arg.first() {
        Some(Item::Map(m)) => Ok(m),
        _ => Err(Error::new("XPTY0004", "expected a map")),
    }
}

fn key_arg(arg: &Sequence) -> Result<&AtomicValue> {
    opt_atomic(arg).ok_or_else(|| Error::new("XPTY0004", "expected a single atomic key"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Duplicates {
    Reject,
    UseFirst,
    UseLast,
    UseAny,
    Combine,
}

/// The `duplicates` option of `map:merge` (§17.1.1).
fn duplicates_option(ctx: &dyn FunctionContext, options: &Sequence) -> Result<Duplicates> {
    let Some(value) = super::json::option(ctx, Some(options), "duplicates", "xs:string")? else {
        return Ok(Duplicates::UseFirst);
    };
    Ok(match &*string_arg(&value) {
        "reject" => Duplicates::Reject,
        "use-first" => Duplicates::UseFirst,
        "use-last" => Duplicates::UseLast,
        "use-any" => Duplicates::UseAny,
        "combine" => Duplicates::Combine,
        other => return Err(Error::new("FOJS0005", format!("invalid value '{other}' for the 'duplicates' option"))),
    })
}

fn merge(ctx: &dyn FunctionContext, maps: &Sequence, duplicates: Duplicates) -> Result<Sequence> {
    // The first one shares its entries with the result: `fold-left` often adds a few to many.
    let mut out = match maps.first() {
        Some(Item::Map(first)) => first.clone(),
        _ => XdmMap::new(),
    };
    for (i, item) in maps.iter().enumerate() {
        let Item::Map(map) = item else {
            return Err(Error::new("XPTY0004", "map:merge requires maps"));
        };
        if i == 0 {
            continue;
        }
        for (k, v) in map.entries() {
            match out.get(k) {
                None => out.insert(k.clone(), v.clone()),
                Some(existing) => match duplicates {
                    Duplicates::Reject => {
                        ctx.budget().spend(digits_cost(k))?;
                        return Err(Error::new("FOJS0003", format!("duplicate key {} in map:merge", k.string_value())));
                    }
                    Duplicates::UseFirst | Duplicates::UseAny => {}
                    Duplicates::UseLast => out.insert(k.clone(), v.clone()),
                    Duplicates::Combine => {
                        let combined = existing.clone().followed_by(v.clone());
                        ctx.limits().check_sequence_length(combined.len())?;
                        ctx.budget().spend_items(combined.len())?;
                        out.insert(k.clone(), combined);
                    }
                },
            }
        }
    }
    Ok(Sequence::one(Item::Map(out)))
}

/// `map:find`: all values for `key` in maps reachable through maps and
/// arrays, in depth-first order.
fn find(ctx: &dyn FunctionContext, input: &Sequence, key: &AtomicValue) -> Result<Sequence> {
    let mut found = Vec::new();
    let mut pending: Vec<Item> = input.iter().rev().cloned().collect();
    while let Some(item) = pending.pop() {
        ctx.budget().spend(1)?;
        match item {
            Item::Map(m) => {
                ctx.budget().spend_items(m.len())?;
                if let Some(v) = m.get(key) {
                    found.push(v.clone());
                    ctx.limits().check_sequence_length(found.len())?;
                }
                let mut children: Vec<Item> = m.entries().flat_map(|(_, v)| v.iter().cloned()).collect();
                children.reverse();
                pending.extend(children);
            }
            Item::Array(a) => {
                ctx.budget().spend_items(a.len())?;
                let mut children: Vec<Item> = a.members().iter().flat_map(|m| m.iter().cloned()).collect();
                children.reverse();
                pending.extend(children);
            }
            _ => {}
        }
    }
    Ok(Sequence::one(Item::Array(XdmArray::new(found))))
}

fn fn_for_each(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let map = map_arg(&a[0])?.clone();
    let f = function_arg(&a[1])?;
    let mut out = Vec::new();
    for (k, v) in map.entries() {
        out.extend(ctx.call_function(&f, vec![Sequence::from(k.clone()), v.clone()])?.iter().cloned());
        ctx.limits().check_sequence_length(out.len())?;
    }
    Ok(Sequence::from_vec(out))
}
