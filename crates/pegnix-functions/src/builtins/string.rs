//! Functions on strings (F&O 3.1 §5).
//!
//! String positions and lengths are measured in Unicode codepoints, not
//! bytes. Whitespace means XML whitespace (#x20, #x9, #xD, #xA).

use pegnix_xdm::chars::{collapse_whitespace, is_xml_char};
use pegnix_xdm::{AtomicValue, Error, Item, Result, Sequence};

use super::Registrar;
use super::util::{collation, context_item, double_arg, opt_string, round_half_up, string_arg, string_result};
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add_variadic("concat", &["xs:anyAtomicType?", "xs:anyAtomicType?"], "xs:string", fn_concat);
    r.add("string-join", &["xs:anyAtomicType*"], "xs:string", fn_string_join);
    r.add("string-join", &["xs:anyAtomicType*", "xs:string"], "xs:string", fn_string_join);
    r.add("substring", &["xs:string?", "xs:double"], "xs:string", fn_substring);
    r.add("substring", &["xs:string?", "xs:double", "xs:double"], "xs:string", fn_substring);
    r.add_focus("string-length", &[], "xs:integer", |ctx, _| {
        Ok(Sequence::from(context_item(ctx)?.string_value()?.chars().count()))
    });
    r.add("string-length", &["xs:string?"], "xs:integer", |_, a| Ok(Sequence::from(string_arg(&a[0]).chars().count())));
    r.add_focus("normalize-space", &[], "xs:string", |ctx, _| {
        let s = context_item(ctx)?.string_value()?;
        string_result(ctx, collapse_whitespace(&s))
    });
    r.add("normalize-space", &["xs:string?"], "xs:string", |ctx, a| {
        string_result(ctx, collapse_whitespace(&string_arg(&a[0])))
    });
    r.add("upper-case", &["xs:string?"], "xs:string", |ctx, a| string_result(ctx, string_arg(&a[0]).to_uppercase()));
    r.add("lower-case", &["xs:string?"], "xs:string", |ctx, a| string_result(ctx, string_arg(&a[0]).to_lowercase()));
    r.add("translate", &["xs:string?", "xs:string", "xs:string"], "xs:string", fn_translate);
    r.add("codepoints-to-string", &["xs:integer*"], "xs:string", fn_codepoints_to_string);
    r.add("string-to-codepoints", &["xs:string?"], "xs:integer*", |_, a| {
        Ok(string_arg(&a[0]).chars().map(|c| Item::Atomic(AtomicValue::from(i64::from(u32::from(c))))).collect())
    });
    r.add("compare", &["xs:string?", "xs:string?"], "xs:integer?", fn_compare);
    r.add("compare", &["xs:string?", "xs:string?", "xs:string"], "xs:integer?", fn_compare);
    r.add("codepoint-equal", &["xs:string?", "xs:string?"], "xs:boolean?", |_, a| {
        Ok(match (opt_string(&a[0]), opt_string(&a[1])) {
            (Some(x), Some(y)) => Sequence::from(x == y),
            _ => Sequence::empty(),
        })
    });
    for (name, f) in [
        ("contains", fn_contains as crate::NativeFunction),
        ("starts-with", fn_starts_with),
        ("ends-with", fn_ends_with),
        ("substring-before", fn_substring_before),
        ("substring-after", fn_substring_after),
    ] {
        let result = if name.starts_with("substring") { "xs:string" } else { "xs:boolean" };
        r.add(name, &["xs:string?", "xs:string?"], result, f);
        r.add(name, &["xs:string?", "xs:string?", "xs:string"], result, f);
    }
}

fn fn_concat(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let mut out = String::new();
    for arg in a {
        out.push_str(&string_arg(arg));
        ctx.limits().check_string_length(out.len())?;
    }
    string_result(ctx, out)
}

fn fn_string_join(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let separator = a.get(1).map(string_arg).unwrap_or_default();
    let mut out = String::new();
    for (i, item) in a[0].iter().enumerate() {
        if i > 0 {
            out.push_str(&separator);
        }
        out.push_str(&item.string_value()?);
        ctx.limits().check_string_length(out.len())?;
    }
    string_result(ctx, out)
}

fn fn_substring(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let s = string_arg(&a[0]);
    let start = round_half_up(double_arg(&a[1]));
    let end = match a.get(2) {
        Some(len) => start + round_half_up(double_arg(len)),
        None => f64::INFINITY,
    };
    let out: String = s
        .chars()
        .enumerate()
        .filter(|(i, _)| {
            let p = (*i + 1) as f64;
            p >= start && p < end
        })
        .map(|(_, c)| c)
        .collect();
    string_result(ctx, out)
}

fn fn_translate(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let s = string_arg(&a[0]);
    let from: Vec<char> = string_arg(&a[1]).chars().collect();
    let to: Vec<char> = string_arg(&a[2]).chars().collect();
    let out: String = s
        .chars()
        .filter_map(|c| match from.iter().position(|&f| f == c) {
            Some(i) => to.get(i).copied(),
            None => Some(c),
        })
        .collect();
    string_result(ctx, out)
}

fn fn_codepoints_to_string(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let mut out = String::new();
    for item in a[0].iter() {
        let cp = match item.as_atomic() {
            Some(AtomicValue::Integer(i, _)) => i.to_i128().unwrap_or(-1),
            _ => -1,
        };
        let c = u32::try_from(cp).ok().and_then(char::from_u32).filter(|c| is_xml_char(*c));
        match c {
            Some(c) => out.push(c),
            None => return Err(Error::new("FOCH0001", format!("{cp} is not a valid XML character"))),
        }
    }
    string_result(ctx, out)
}

fn fn_compare(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let c = collation(ctx, a.get(2))?;
    Ok(match (opt_string(&a[0]), opt_string(&a[1])) {
        (Some(x), Some(y)) => Sequence::from(c.fold(&x).cmp(&c.fold(&y)) as i64),
        _ => Sequence::empty(),
    })
}

/// The two string arguments and the folded forms used for matching.
struct Pair {
    original: String,
    folded: String,
    search: String,
}

fn pair(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Pair> {
    let c = collation(ctx, a.get(2))?;
    let original = string_arg(&a[0]);
    let folded = c.fold(&original).into_owned();
    let search = c.fold(&string_arg(&a[1])).into_owned();
    Ok(Pair { original, folded, search })
}

fn fn_contains(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    Ok(Sequence::from(p.folded.contains(p.search.as_str())))
}

fn fn_starts_with(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    Ok(Sequence::from(p.folded.starts_with(p.search.as_str())))
}

fn fn_ends_with(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    Ok(Sequence::from(p.folded.ends_with(p.search.as_str())))
}

fn fn_substring_before(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    let out = p.folded.find(p.search.as_str()).map(|i| p.original[..i].to_owned()).unwrap_or_default();
    string_result(ctx, out)
}

fn fn_substring_after(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    let out = p.folded.find(p.search.as_str()).map(|i| p.original[i + p.search.len()..].to_owned()).unwrap_or_default();
    string_result(ctx, out)
}
