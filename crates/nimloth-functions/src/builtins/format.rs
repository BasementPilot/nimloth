//! `fn:format-integer`, `fn:format-number` (F&O 3.1 §4.6, §4.7) and the
//! date/time formatting functions (§9.8).

use nimloth_xdm::chars::is_xml_whitespace;
use nimloth_xdm::{AtomicValue, Error, QName, Result, Sequence};

use super::Registrar;
use super::util::{opt_atomic, opt_string, string_arg, string_result};
use crate::context::FunctionContext;
use crate::format::datetime::{self, Kind};
use crate::format::number::format_number;
use crate::format::numbering::{Style, format_modifier, format_unsigned, primary_token};
use crate::languages;

pub(super) fn register(r: &mut Registrar<'_>) {
    // The default language is part of the context.
    r.add_context("format-integer", &["xs:integer?", "xs:string"], "xs:string", fn_format_integer);
    r.add_context("format-integer", &["xs:integer?", "xs:string", "xs:string?"], "xs:string", fn_format_integer);
    r.add_context("format-number", &["xs:numeric?", "xs:string"], "xs:string", fn_format_number);
    r.add_context("format-number", &["xs:numeric?", "xs:string", "xs:string?"], "xs:string", fn_format_number);
    for (name, ty, kind) in [
        ("format-dateTime", "xs:dateTime?", Kind::DateTime),
        ("format-date", "xs:date?", Kind::Date),
        ("format-time", "xs:time?", Kind::Time),
    ] {
        let f: crate::NativeFunction = match kind {
            Kind::DateTime => |c, a| fn_format_date_time(c, a, Kind::DateTime),
            Kind::Date => |c, a| fn_format_date_time(c, a, Kind::Date),
            Kind::Time => |c, a| fn_format_date_time(c, a, Kind::Time),
        };
        r.add_context(name, &[ty, "xs:string"], "xs:string?", f);
        r.add_context(name, &[ty, "xs:string", "xs:string?", "xs:string?", "xs:string?"], "xs:string?", f);
    }
}

fn fn_format_integer(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let picture = string_arg(&a[1]);
    // The last semicolon separates the primary token from the modifier.
    let (primary, modifier) = match picture.rfind(';') {
        Some(i) => (&picture[..i], &picture[i + 1..]),
        None => (&*picture, ""),
    };
    let numbering = primary_token(primary)?;
    let (ordinal, variant) = format_modifier(modifier)?;
    // The default language is used if the requested one is not supported.
    let language = a.get(2).and_then(opt_string).and_then(|l| languages::find(&l));
    let language = language.unwrap_or_else(|| languages::default(ctx.default_language()));
    let Some(AtomicValue::Integer(value, _)) = opt_atomic(&a[0]) else {
        return string_result(ctx, String::new());
    };
    let text = value.to_string();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, text.as_str()),
    };
    let mut out = format_unsigned(digits, &numbering, Style { language, ordinal, variant });
    if negative {
        out.insert(0, '-');
    }
    string_result(ctx, out)
}

/// Resolves the name of a decimal format (§4.7.2) or calendar (§9.8.4.8): an EQName or a lexical QName whose
/// prefix is bound in the static context.
fn find_name(ctx: &dyn FunctionContext, name: &str) -> Option<QName> {
    let name = name.trim_matches(is_xml_whitespace);
    if let Some(rest) = name.strip_prefix("Q{") {
        let (uri, local) = rest.split_once('}').filter(|(_, local)| nimloth_xdm::chars::is_ncname(local))?;
        return Some(QName::new(if uri.is_empty() { None } else { Some(uri) }, local));
    }
    match name.split_once(':') {
        Some((prefix, local)) => {
            if !nimloth_xdm::chars::is_ncname(prefix) || !nimloth_xdm::chars::is_ncname(local) {
                return None;
            }
            Some(QName::with_prefix(Some(prefix), Some(ctx.resolve_prefix(prefix)?), local))
        }
        None => nimloth_xdm::chars::is_ncname(name).then(|| QName::local(name)),
    }
}

fn decimal_format_name(ctx: &dyn FunctionContext, name: &str) -> Result<QName> {
    find_name(ctx, name).ok_or_else(|| Error::new("FODF1280", format!("unknown decimal format '{name}'")))
}

fn fn_format_number(ctx: &mut dyn FunctionContext, a: &[Sequence]) -> Result<Sequence> {
    let format = match a.get(2).and_then(opt_string) {
        Some(name) => {
            let qname = decimal_format_name(ctx, &name)?;
            ctx.decimal_format(Some(&qname))
                .ok_or_else(|| Error::new("FODF1280", format!("unknown decimal format '{name}'")))?
        }
        None => ctx.decimal_format(None).unwrap_or_else(|| crate::DecimalFormat::standard()),
    };
    let result = format_number(opt_atomic(&a[0]), &string_arg(&a[1]), format)?;
    string_result(ctx, result)
}

fn fn_format_date_time(ctx: &mut dyn FunctionContext, a: &[Sequence], kind: Kind) -> Result<Sequence> {
    let picture = string_arg(&a[1]);
    let language = a.get(2).and_then(opt_string).filter(|l| !l.is_empty());
    let language = datetime::Wanted { named: language.as_deref(), default: ctx.default_language() };
    let calendar = a.get(3).and_then(opt_string);
    let place = a.get(4).and_then(opt_string);
    let Some(AtomicValue::DateTime(value, _)) = opt_atomic(&a[0]) else {
        return Ok(Sequence::empty());
    };
    let calendar = calendar.map(|name| {
        find_name(ctx, &name).ok_or_else(|| Error::new("FOFD1340", format!("invalid calendar name '{name}'")))
    });
    let calendar = calendar.transpose()?;
    let out = datetime::format(value, kind, &picture, language, calendar.as_ref(), place.as_deref())?;
    string_result(ctx, out)
}
