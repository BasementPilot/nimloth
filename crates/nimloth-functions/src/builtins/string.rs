//! Functions on strings (F&O 3.1 §5).
//!
//! String positions and lengths are measured in Unicode codepoints, not
//! bytes. Whitespace means XML whitespace (#x20, #x9, #xD, #xA).

use nimloth_xdm::chars::collapse_whitespace;
use nimloth_xdm::{AtomicValue, Error, Item, Result, Sequence};
use std::borrow::Cow;

use super::Registrar;

use super::util::{collation, context_string, double_arg, opt_string, round_half_up, string_arg, string_result};
use crate::context::FunctionContext;
use crate::unicode::{lower_case, upper_case};

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add_variadic("concat", &["xs:anyAtomicType?", "xs:anyAtomicType?"], "xs:string", fn_concat);
    r.add("string-join", &["xs:anyAtomicType*"], "xs:string", fn_string_join);
    r.add("string-join", &["xs:anyAtomicType*", "xs:string"], "xs:string", fn_string_join);
    r.add("substring", &["xs:string?", "xs:double"], "xs:string", fn_substring);
    r.add("substring", &["xs:string?", "xs:double", "xs:double"], "xs:string", fn_substring);
    r.add_focus("string-length", &[], "xs:integer", |ctx, _| Ok(Sequence::from(context_string(ctx)?.chars().count())));
    r.add("string-length", &["xs:string?"], "xs:integer", |_, a| Ok(Sequence::from(string_arg(&a[0]).chars().count())));
    r.add_focus("normalize-space", &[], "xs:string", |ctx, _| {
        let s = context_string(ctx)?;
        string_result(ctx, collapse_whitespace(&s))
    });
    r.add("normalize-space", &["xs:string?"], "xs:string", |ctx, a| {
        string_result(ctx, collapse_whitespace(&string_arg(&a[0])))
    });
    r.add("upper-case", &["xs:string?"], "xs:string", |ctx, a| string_result(ctx, upper_case(&string_arg(&a[0]))));
    r.add("lower-case", &["xs:string?"], "xs:string", |ctx, a| string_result(ctx, lower_case(&string_arg(&a[0]))));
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
        out.push_str(&item.string_value_cow()?);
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
    let (start, end) = super::sequence::positions(start, end);
    if s.is_ascii() {
        let end = end.min(s.len());
        return string_result(ctx, s.get(start.min(end)..end).unwrap_or_default().to_owned());
    }
    let out: String = s.chars().skip(start).take(end.saturating_sub(start)).collect();
    string_result(ctx, out)
}

fn fn_translate(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let s = string_arg(&a[0]);
    let (from, to) = (string_arg(&a[1]), string_arg(&a[2]));
    // The first occurrence of a character decides (F&O §5.4.8); characters
    // without a counterpart are removed.
    if from.is_ascii() && from.len() <= 64 && to.is_ascii() {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            match from.bytes().position(|f| char::from(f) == c) {
                Some(i) => out.extend(to.as_bytes().get(i).copied().map(char::from)),
                None => out.push(c),
            }
        }
        return string_result(ctx, out);
    }
    let to: Vec<char> = to.chars().collect();
    let mut replacements = std::collections::HashMap::new();
    for (i, c) in from.chars().enumerate() {
        replacements.entry(c).or_insert_with(|| to.get(i).copied());
    }
    let out: String = s.chars().filter_map(|c| replacements.get(&c).copied().unwrap_or(Some(c))).collect();
    string_result(ctx, out)
}

fn fn_codepoints_to_string(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let version = ctx.xml_version();
    let mut out = String::new();
    for item in a[0].iter() {
        let cp = match item.as_atomic() {
            Some(AtomicValue::Integer(i, _)) => i.to_i128().unwrap_or(-1),
            _ => -1,
        };
        let c = u32::try_from(cp).ok().and_then(char::from_u32).filter(|c| version.allows(*c));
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
        (Some(x), Some(y)) => {
            c.charge(x.len() + y.len(), ctx.budget())?;
            Sequence::from(c.compare(&x, &y) as i64)
        }
        _ => Sequence::empty(),
    })
}

/// The two string arguments and the collation used for matching.
struct Pair<'a> {
    input: Cow<'a, str>,
    search: Cow<'a, str>,
    collation: crate::collation::Collation,
}

fn pair<'a>(ctx: &mut dyn FunctionContext, a: &'a [Sequence]) -> Result<Pair<'a>> {
    let collation = collation(ctx, a.get(2))?;
    let (input, search) = (string_arg(&a[0]), string_arg(&a[1]));
    collation.charge(input.len() + search.len(), ctx.budget())?;
    Ok(Pair { input, search, collation })
}

fn fn_contains(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    Ok(Sequence::from(p.collation.find(&p.input, &p.search).is_some()))
}

fn fn_starts_with(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    Ok(Sequence::from(p.collation.starts_with(&p.input, &p.search)))
}

fn fn_ends_with(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    Ok(Sequence::from(p.collation.ends_with(&p.input, &p.search)))
}

fn fn_substring_before(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    let out = p.collation.find(&p.input, &p.search).map(|(start, _)| p.input[..start].to_owned()).unwrap_or_default();
    string_result(ctx, out)
}

fn fn_substring_after(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let p = pair(ctx, a)?;
    let out = p.collation.find(&p.input, &p.search).map(|(_, end)| p.input[end..].to_owned()).unwrap_or_default();
    string_result(ctx, out)
}
