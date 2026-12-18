//! Context functions (F&O 3.1 §16).

use nimloth_xdm::{AtomicValue, Error, Result, Sequence};

use super::Registrar;
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add_focus("position", &[], "xs:integer", fn_position);
    r.add_focus("last", &[], "xs:integer", fn_last);
    r.add("default-collation", &[], "xs:string", |ctx, _| {
        Ok(Sequence::from(AtomicValue::string(ctx.default_collation())))
    });
    r.add("static-base-uri", &[], "xs:anyURI?", |ctx, _| {
        Ok(match ctx.static_base_uri() {
            Some(u) => Sequence::from(AtomicValue::AnyUri(u.into())),
            None => Sequence::empty(),
        })
    });
}

fn absent_focus() -> Error {
    Error::new("XPDY0002", "the context item is absent")
}

fn fn_position(ctx: &mut dyn FunctionContext, _: &[Sequence]) -> Result<Sequence> {
    let p = ctx.context_position().ok_or_else(absent_focus)?;
    Ok(Sequence::from(AtomicValue::from(p)))
}

fn fn_last(ctx: &mut dyn FunctionContext, _: &[Sequence]) -> Result<Sequence> {
    let n = ctx.context_size().ok_or_else(absent_focus)?;
    Ok(Sequence::from(AtomicValue::from(n)))
}
