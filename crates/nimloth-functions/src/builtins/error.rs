//! Errors and diagnostics (F&O 3.1 §3).

use nimloth_xdm::{AtomicValue, Error, QName, Result, Sequence, namespaces};

use super::Registrar;
use super::util::{opt_atomic, string_arg};
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("error", &[], "item()*", fn_error);
    r.add("error", &["xs:QName?"], "item()*", fn_error);
    r.add("error", &["xs:QName?", "xs:string"], "item()*", fn_error);
    r.add("error", &["xs:QName?", "xs:string", "item()*"], "item()*", fn_error);
    r.add_context("trace", &["item()*"], "item()*", fn_trace);
    r.add_context("trace", &["item()*", "xs:string"], "item()*", fn_trace);
}

/// §3.2.1: the destination of the output is implementation-defined. Here it
/// is the host.
fn fn_trace(ctx: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
    let label = args.get(1).map(string_arg);
    ctx.trace(&args[0], label.as_deref());
    Ok(args[0].clone())
}

fn fn_error(_: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
    let code = match args.first().and_then(opt_atomic) {
        Some(AtomicValue::QName(q)) => q.clone(),
        _ => QName::with_prefix(Some("err"), Some(namespaces::ERR), "FOER0000"),
    };
    let message = match args.get(1) {
        Some(d) => string_arg(d).into_owned(),
        None => "error raised by fn:error".to_owned(),
    };
    let error = Error::custom(code, message);
    Err(match args.get(2) {
        Some(value) => error.with_value(value.clone()),
        None => error,
    })
}
