//! Functions on arrays (F&O 3.1 §17.3).

use nimloth_xdm::{AtomicValue, Error, Item, Result, Sequence, XdmArray};

use super::Registrar;
use super::hof::{boolean_result, function_arg, sort_members};
use super::util::integer_arg;
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("array:size", &["array(*)"], "xs:integer", |_, a| {
        Ok(Sequence::from(AtomicValue::from(array_arg(&a[0])?.len())))
    });
    r.add("array:get", &["array(*)", "xs:integer"], "item()*", |_, a| {
        let array = array_arg(&a[0])?;
        Ok(array.get(index(array, integer_arg(&a[1])?)? + 1).cloned().unwrap_or_default())
    });
    r.add("array:put", &["array(*)", "xs:integer", "item()*"], "array(*)", |ctx, a| {
        let array = shared_array(ctx, &a[0])?;
        let i = index(array, integer_arg(&a[1])?)?;
        Ok(array.put(i + 1, a[2].clone()).map(one_array).unwrap_or_default())
    });
    r.add("array:append", &["array(*)", "item()*"], "array(*)", |ctx, a| {
        Ok(one_array(shared_array(ctx, &a[0])?.append(a[1].clone())))
    });
    r.add("array:subarray", &["array(*)", "xs:integer"], "array(*)", |ctx, a| {
        let array = shared_array(ctx, &a[0])?;
        let start = integer_arg(&a[1])?;
        let length = (array.len() as i128 + 1).saturating_sub(start);
        subarray(array, start, length)
    });
    r.add("array:subarray", &["array(*)", "xs:integer", "xs:integer"], "array(*)", |ctx, a| {
        subarray(shared_array(ctx, &a[0])?, integer_arg(&a[1])?, integer_arg(&a[2])?)
    });
    r.add("array:remove", &["array(*)", "xs:integer*"], "array(*)", |_, a| {
        let array = array_arg(&a[0])?;
        let mut remove = std::collections::HashSet::new();
        for item in a[1].iter() {
            let position = match item.as_atomic() {
                Some(AtomicValue::Integer(i, _)) => i.to_i128().unwrap_or(0),
                _ => 0,
            };
            remove.insert(index(array, position)?);
        }
        // What is left can share the memory if it is in one piece.
        let last = array.len().saturating_sub(1);
        if remove.len() == 1 && (remove.contains(&0) || remove.contains(&last)) {
            return Ok(one_array(array.slice(usize::from(remove.contains(&0)), last)));
        }
        let members =
            array.members().iter().enumerate().filter(|(i, _)| !remove.contains(i)).map(|(_, m)| m.clone()).collect();
        Ok(array_result(members))
    });
    r.add("array:insert-before", &["array(*)", "xs:integer", "item()*"], "array(*)", |_, a| {
        let array = array_arg(&a[0])?;
        let position = integer_arg(&a[1])?;
        if position < 1 || position > array.len() as i128 + 1 {
            return Err(out_of_bounds(position, array.len()));
        }
        let mut members = array.members().to_vec();
        members.insert((position - 1) as usize, a[2].clone());
        Ok(array_result(members))
    });
    r.add("array:head", &["array(*)"], "item()*", |_, a| {
        array_arg(&a[0])?.get(1).cloned().ok_or_else(|| Error::new("FOAY0001", "array:head of an empty array"))
    });
    r.add("array:tail", &["array(*)"], "array(*)", |ctx, a| {
        let array = shared_array(ctx, &a[0])?;
        if array.is_empty() {
            return Err(Error::new("FOAY0001", "array:tail of an empty array"));
        }
        Ok(one_array(array.slice(1, usize::MAX)))
    });
    r.add("array:reverse", &["array(*)"], "array(*)", |_, a| {
        Ok(array_result(array_arg(&a[0])?.members().iter().rev().cloned().collect()))
    });
    r.add("array:join", &["array(*)*"], "array(*)", |ctx, a| {
        let mut members = Vec::new();
        for item in a[0].iter() {
            match item {
                Item::Array(array) => {
                    members.extend(array.members().iter().cloned());
                    ctx.limits().check_sequence_length(members.len())?;
                }
                _ => return Err(Error::new("XPTY0004", "array:join requires arrays")),
            }
        }
        Ok(array_result(members))
    });
    r.add("array:flatten", &["item()*"], "item()*", |ctx, a| {
        let mut out = Vec::new();
        let mut pending: Vec<Item> = a[0].iter().rev().cloned().collect();
        while let Some(item) = pending.pop() {
            match item {
                Item::Array(array) => {
                    ctx.budget().spend_items(array.len() + 1)?;
                    pending.extend(array.members().iter().rev().flat_map(|m| m.iter().rev().cloned()))
                }
                other => {
                    out.push(other);
                    ctx.limits().check_sequence_length(out.len())?;
                    ctx.budget().spend(1)?;
                }
            }
        }
        Ok(Sequence::from_vec(out))
    });
    r.add("array:for-each", &["array(*)", "function(item()*) as item()*"], "array(*)", |ctx, a| {
        let array = array_arg(&a[0])?.clone();
        let f = function_arg(&a[1])?;
        let members = array.members().iter().map(|m| ctx.call_function(&f, vec![m.clone()])).collect::<Result<_>>()?;
        Ok(array_result(members))
    });
    r.add("array:filter", &["array(*)", "function(item()*) as xs:boolean"], "array(*)", |ctx, a| {
        let array = array_arg(&a[0])?.clone();
        let f = function_arg(&a[1])?;
        let mut members = Vec::new();
        for m in array.members() {
            if boolean_result(&ctx.call_function(&f, vec![m.clone()])?)? {
                members.push(m.clone());
            }
        }
        Ok(array_result(members))
    });
    r.add("array:fold-left", &["array(*)", "item()*", "function(item()*, item()*) as item()*"], "item()*", |ctx, a| {
        let array = array_arg(&a[0])?.clone();
        let f = function_arg(&a[2])?;
        let mut acc = a[1].clone();
        for m in array.members() {
            acc = ctx.call_function(&f, vec![acc, m.clone()])?;
        }
        Ok(acc)
    });
    r.add(
        "array:fold-right",
        &["array(*)", "item()*", "function(item()*, item()*) as item()*"],
        "item()*",
        |ctx, a| {
            let array = array_arg(&a[0])?.clone();
            let f = function_arg(&a[2])?;
            let mut acc = a[1].clone();
            for m in array.members().iter().rev() {
                acc = ctx.call_function(&f, vec![m.clone(), acc])?;
            }
            Ok(acc)
        },
    );
    r.add(
        "array:for-each-pair",
        &["array(*)", "array(*)", "function(item()*, item()*) as item()*"],
        "array(*)",
        fn_for_each_pair,
    );
    r.add("array:sort", &["array(*)"], "array(*)", |ctx, a| {
        let array = array_arg(&a[0])?.clone();
        Ok(Sequence::one(Item::Array(sort_members(ctx, &array, None, None)?)))
    });
    r.add("array:sort", &["array(*)", "xs:string?"], "array(*)", |ctx, a| {
        let array = array_arg(&a[0])?.clone();
        Ok(Sequence::one(Item::Array(sort_members(ctx, &array, a.get(1), None)?)))
    });
    r.add("array:sort", &["array(*)", "xs:string?", "function(item()*) as xs:anyAtomicType*"], "array(*)", |ctx, a| {
        let array = array_arg(&a[0])?.clone();
        let key = function_arg(&a[2])?;
        Ok(Sequence::one(Item::Array(sort_members(ctx, &array, a.get(1), Some(&key))?)))
    });
}

fn array_arg(arg: &Sequence) -> Result<&XdmArray> {
    match arg.first() {
        Some(Item::Array(a)) => Ok(a),
        _ => Err(Error::new("XPTY0004", "expected an array")),
    }
}

/// An array for a new version of it that shares most of the members, with steps for the rest.
fn shared_array<'a>(ctx: &mut dyn FunctionContext, arg: &'a Sequence) -> Result<&'a XdmArray> {
    let array = array_arg(arg)?;
    ctx.budget().spend_items(array.len() / 16)?;
    Ok(array)
}

fn array_result(members: Vec<Sequence>) -> Sequence {
    one_array(XdmArray::new(members))
}

fn one_array(array: XdmArray) -> Sequence {
    Sequence::one(Item::Array(array))
}

fn out_of_bounds(position: i128, size: usize) -> Error {
    Error::new("FOAY0001", format!("array index {position} is out of bounds (size {size})"))
}

/// A 1-based position to a 0-based index, or `FOAY0001`.
fn index(array: &XdmArray, position: i128) -> Result<usize> {
    if position >= 1 && position <= array.len() as i128 {
        Ok((position - 1) as usize)
    } else {
        Err(out_of_bounds(position, array.len()))
    }
}

fn subarray(array: &XdmArray, start: i128, length: i128) -> Result<Sequence> {
    // Without a length, only the start can be wrong.
    if length < 0 && start <= array.len() as i128 + 1 {
        return Err(Error::new("FOAY0002", "array:subarray length must not be negative"));
    }
    if start < 1 || start > array.len() as i128 + 1 {
        return Err(out_of_bounds(start, array.len()));
    }
    if length > array.len() as i128 + 1 - start {
        return Err(out_of_bounds((start - 1).saturating_add(length), array.len()));
    }
    let from = (start - 1) as usize;
    Ok(one_array(array.slice(from, length as usize)))
}

fn fn_for_each_pair(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let x = array_arg(&a[0])?.clone();
    let y = array_arg(&a[1])?.clone();
    let f = function_arg(&a[2])?;
    let mut members = Vec::new();
    for (p, q) in x.members().iter().zip(y.members()) {
        members.push(ctx.call_function(&f, vec![p.clone(), q.clone()])?);
    }
    Ok(array_result(members))
}
