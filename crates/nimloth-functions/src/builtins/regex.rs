//! Regular expression functions (F&O 3.1 §5.6) and `fn:normalize-unicode`
//! (§5.4.6).

use nimloth_xdm::{DocumentBuilder, Error, Item, QName, Result, Sequence, namespaces};

use super::Registrar;
use super::util::{string_arg, string_result};
use crate::context::FunctionContext;
use crate::regex::{Captures, Regex};
use crate::unicode::{NormalizationForm, fully_normalize, normalize};

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("matches", &["xs:string?", "xs:string"], "xs:boolean", fn_matches);
    r.add("matches", &["xs:string?", "xs:string", "xs:string"], "xs:boolean", fn_matches);
    r.add("replace", &["xs:string?", "xs:string", "xs:string"], "xs:string", fn_replace);
    r.add("replace", &["xs:string?", "xs:string", "xs:string", "xs:string"], "xs:string", fn_replace);
    r.add("tokenize", &["xs:string?"], "xs:string*", fn_tokenize_space);
    r.add("tokenize", &["xs:string?", "xs:string"], "xs:string*", fn_tokenize);
    r.add("tokenize", &["xs:string?", "xs:string", "xs:string"], "xs:string*", fn_tokenize);
    r.add("analyze-string", &["xs:string?", "xs:string"], "element()", fn_analyze_string);
    r.add("analyze-string", &["xs:string?", "xs:string", "xs:string"], "element()", fn_analyze_string);
    r.add("normalize-unicode", &["xs:string?"], "xs:string", fn_normalize_unicode);
    r.add("normalize-unicode", &["xs:string?", "xs:string"], "xs:string", fn_normalize_unicode);
}

/// Compiles argument `pattern` with the flags in argument `flags`.
fn regex(ctx: &dyn FunctionContext, a: &[Sequence], pattern: usize, flags: usize) -> Result<std::sync::Arc<Regex>> {
    let flags = a.get(flags).map(string_arg).unwrap_or_default();
    Regex::new(&string_arg(&a[pattern]), &flags, ctx.budget())
}

/// Rejects expressions that match the zero-length string (`FORX0003`).
fn require_nonempty_matches(ctx: &dyn FunctionContext, regex: &Regex) -> Result<()> {
    if regex.matches_empty(ctx.budget())? {
        return Err(Error::new("FORX0003", "the regular expression matches a zero-length string"));
    }
    Ok(())
}

fn text(chars: &[char], (s, e): (usize, usize)) -> String {
    chars.get(s..e).map(|c| c.iter().collect()).unwrap_or_default()
}

fn fn_matches(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let regex = regex(ctx, a, 1, 2)?;
    if regex.is_plain() {
        let mut matches = false;
        regex.each_plain(&string_arg(&a[0]), ctx.budget(), &mut |_, _| {
            matches = true;
            Ok(false)
        })?;
        return Ok(Sequence::from(matches));
    }
    let input: Vec<char> = string_arg(&a[0]).chars().collect();
    Ok(Sequence::from(regex.find(&input, 0, ctx.budget())?.is_some()))
}

/// A parsed replacement string.
enum Part {
    Literal(String),
    Group(usize),
}

/// Parses `$N`, `\$` and `\\` in a replacement string (§5.6.3).
fn replacement(s: &str, groups: usize) -> Result<Vec<Part>> {
    let bad = || Error::new("FORX0004", format!("invalid replacement string '{s}'"));
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(c @ ('\\' | '$')) => literal.push(c),
                _ => return Err(bad()),
            },
            '$' => {
                let mut digits = String::new();
                while let Some(d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                    digits.push(*d);
                    chars.next();
                }
                if digits.is_empty() {
                    return Err(bad());
                }
                // Strip trailing digits (as literals) while N > S and N > 9.
                let mut tail = String::new();
                loop {
                    let n: usize = digits.parse().unwrap_or(usize::MAX);
                    if n <= groups || n <= 9 || digits.len() == 1 {
                        if !literal.is_empty() {
                            parts.push(Part::Literal(std::mem::take(&mut literal)));
                        }
                        // Groups above S (up to 9) are replaced by nothing.
                        parts.push(Part::Group(if n <= groups { n } else { usize::MAX }));
                        break;
                    }
                    if let Some(last) = digits.pop() {
                        tail.insert(0, last);
                    }
                }
                literal.push_str(&tail);
            }
            c => literal.push(c),
        }
    }
    if !literal.is_empty() {
        parts.push(Part::Literal(literal));
    }
    Ok(parts)
}

fn fn_replace(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let flags = a.get(3).map(string_arg).unwrap_or_default();
    let regex = regex(ctx, a, 1, 3)?;
    let template = string_arg(&a[2]);
    let parts = if flags.contains('q') {
        vec![Part::Literal(template.into_owned())]
    } else {
        replacement(&template, regex.groups())?
    };
    require_nonempty_matches(ctx, &regex)?;
    if regex.is_plain() {
        return replace_plain(ctx, &regex, &string_arg(&a[0]), &parts);
    }
    let input: Vec<char> = string_arg(&a[0]).chars().collect();
    let mut out = String::new();
    let mut last = 0;
    for m in regex.find_all(&input, ctx.budget())? {
        let (s, e) = m.span();
        out.extend(&input[last..s]);
        ctx.budget().spend_items(parts.len())?;
        for part in &parts {
            match part {
                Part::Literal(l) => out.push_str(l),
                Part::Group(n) => {
                    if let Some(span) = m.group(*n) {
                        out.push_str(&text(&input, span));
                    }
                }
            }
        }
        ctx.limits().check_string_length(out.len())?;
        last = e;
    }
    out.extend(&input[last..]);
    string_result(ctx, out)
}

fn replace_plain(ctx: &dyn FunctionContext, regex: &Regex, input: &str, parts: &[Part]) -> Result<Sequence> {
    let mut out = String::with_capacity(input.len());
    let mut last = 0;
    regex.each_plain(input, ctx.budget(), &mut |s, e| {
        out.push_str(input.get(last..s).unwrap_or_default());
        ctx.budget().spend_items(parts.len())?;
        for part in parts {
            match part {
                Part::Literal(l) => out.push_str(l),
                Part::Group(0) => out.push_str(input.get(s..e).unwrap_or_default()),
                Part::Group(_) => {}
            }
        }
        ctx.limits().check_string_length(out.len())?;
        last = e;
        Ok(true)
    })?;
    out.push_str(input.get(last..).unwrap_or_default());
    string_result(ctx, out)
}

fn tokenize_plain(ctx: &dyn FunctionContext, regex: &Regex, input: &str) -> Result<Sequence> {
    let token =
        |s: usize, e: usize| Item::Atomic(nimloth_xdm::AtomicValue::string(input.get(s..e).unwrap_or_default()));
    let mut out = Vec::new();
    let mut last = 0;
    regex.each_plain(input, ctx.budget(), &mut |s, e| {
        out.push(token(last, s));
        last = e;
        ctx.limits().check_sequence_length(out.len())?;
        Ok(true)
    })?;
    out.push(token(last, input.len()));
    Ok(Sequence::from_vec(out))
}

fn fn_tokenize_space(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let s = string_arg(&a[0]);
    let mut out = Vec::new();
    for token in s.split([' ', '\t', '\n', '\r']).filter(|t| !t.is_empty()) {
        out.push(Item::Atomic(nimloth_xdm::AtomicValue::string(token)));
    }
    ctx.limits().check_sequence_length(out.len())?;
    Ok(Sequence::from_vec(out))
}

fn fn_tokenize(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let regex = regex(ctx, a, 1, 2)?;
    require_nonempty_matches(ctx, &regex)?;
    let input = string_arg(&a[0]);
    if input.is_empty() {
        return Ok(Sequence::empty());
    }
    if regex.is_plain() {
        return tokenize_plain(ctx, &regex, &input);
    }
    let input: Vec<char> = input.chars().collect();
    let mut out = Vec::new();
    let mut last = 0;
    for m in regex.find_all(&input, ctx.budget())? {
        let (s, e) = m.span();
        out.push(Item::Atomic(nimloth_xdm::AtomicValue::string(text(&input, (last, s)))));
        last = e;
        ctx.limits().check_sequence_length(out.len())?;
    }
    out.push(Item::Atomic(nimloth_xdm::AtomicValue::string(text(&input, (last, input.len())))));
    Ok(Sequence::from_vec(out))
}

fn fn_name(local: &str) -> QName {
    QName::with_prefix(Some("fn"), Some(namespaces::FN), local)
}

/// Writes the groups of one match as nested `fn:group` elements.
fn emit_groups(b: &mut DocumentBuilder, regex: &Regex, input: &[char], m: &Captures) -> Result<()> {
    let (ms, me) = m.span();
    let mut groups: Vec<(usize, usize, usize)> =
        (1..=regex.groups()).filter_map(|g| m.group(g).map(|(s, e)| (g, s, e))).collect();
    // Of groups that start at the same place, the outer ones and the empty ones before have the lower numbers.
    groups.sort_by_key(|(g, start, _)| (*start, *g));
    let is_ancestor = |a: usize, mut g: usize| {
        while let Some(p) = regex.parent(g) {
            if p == a {
                return true;
            }
            g = p;
        }
        false
    };
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut cursor = ms;
    for (g, s, e) in groups {
        if s < ms || e > me {
            continue;
        }
        while let Some(&(top, end)) = stack.last() {
            if is_ancestor(top, g) && e <= end && s >= cursor {
                break;
            }
            b.text(&text(input, (cursor, end.max(cursor))));
            b.end_element()?;
            cursor = cursor.max(end);
            stack.pop();
        }
        if s < cursor {
            continue;
        }
        b.text(&text(input, (cursor, s)));
        b.start_element(fn_name("group"), &[])?;
        b.attribute(QName::local("nr"), &g.to_string())?;
        cursor = s;
        stack.push((g, e));
    }
    while let Some((_, end)) = stack.pop() {
        b.text(&text(input, (cursor, end.max(cursor))));
        b.end_element()?;
        cursor = cursor.max(end);
    }
    b.text(&text(input, (cursor, me)));
    Ok(())
}

fn fn_analyze_string(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let regex = regex(ctx, a, 1, 2)?;
    require_nonempty_matches(ctx, &regex)?;
    let input: Vec<char> = string_arg(&a[0]).chars().collect();
    let mut b = DocumentBuilder::new();
    if let Some(base) = ctx.static_base_uri() {
        b.set_base_uri(base);
    }
    b.start_element(fn_name("analyze-string-result"), &[(Some("fn"), namespaces::FN)])?;
    let mut last = 0;
    for m in regex.find_all(&input, ctx.budget())? {
        let (s, e) = m.span();
        if s > last {
            b.start_element(fn_name("non-match"), &[])?;
            b.text(&text(&input, (last, s)));
            b.end_element()?;
        }
        b.start_element(fn_name("match"), &[])?;
        ctx.budget().spend_items(1 + regex.groups())?;
        emit_groups(&mut b, &regex, &input, &m)?;
        b.end_element()?;
        last = e;
    }
    if last < input.len() {
        b.start_element(fn_name("non-match"), &[])?;
        b.text(&text(&input, (last, input.len())));
        b.end_element()?;
    }
    b.end_element()?;
    let mut doc = b.finish()?;
    // A schema-aware processor returns a validated tree (F&O 3.1 §5.6.6).
    if let Some(schema) = ctx.schema() {
        doc = schema.validate_function_result(&doc)?;
    }
    let element = doc.root().children().next().ok_or_else(|| Error::new("FOER0000", "empty analyze-string result"))?;
    Ok(Sequence::from(Item::Node(element)))
}

fn fn_normalize_unicode(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let s = string_arg(&a[0]);
    let form = a.get(1).map(string_arg).unwrap_or_else(|| "NFC".into());
    let form = form.trim_matches([' ', '\t', '\n', '\r']).to_ascii_uppercase();
    let form = match form.as_str() {
        "" => return string_result(ctx, s.into_owned()),
        "NFC" => NormalizationForm::Nfc,
        "NFD" => NormalizationForm::Nfd,
        "NFKC" => NormalizationForm::Nfkc,
        "NFKD" => NormalizationForm::Nfkd,
        "FULLY-NORMALIZED" => return string_result(ctx, fully_normalize(&s)),
        other => {
            return Err(Error::new("FOCH0003", format!("unsupported normalization form '{other}'")));
        }
    };
    string_result(ctx, normalize(&s, form))
}
