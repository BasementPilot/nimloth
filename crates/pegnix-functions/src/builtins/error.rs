//! Errors and diagnostics (F&O 3.1 §3).

use pegnix_xdm::{AtomicValue, Error, QName, Result, Sequence, namespaces};

use super::Registrar;
use super::util::{opt_atomic, string_arg};
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("error", &[], "item()*", fn_error);
    r.add("error", &["xs:QName?"], "item()*", fn_error);
    r.add("error", &["xs:QName?", "xs:string"], "item()*", fn_error);
    r.add("error", &["xs:QName?", "xs:string", "item()*"], "item()*", fn_error);
    // fn:trace's output destination is implementation-dependent; Pegnix
    // currently discards it (a host-configurable trace sink is planned).
    r.add("trace", &["item()*"], "item()*", |_, args| Ok(args[0].clone()));
    r.add("trace", &["item()*", "xs:string"], "item()*", |_, args| Ok(args[0].clone()));
}

fn fn_error(_: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
    let code = match args.first().and_then(opt_atomic) {
        Some(AtomicValue::QName(q)) => q.clone(),
        _ => QName::with_prefix(Some("err"), Some(namespaces::ERR), "FOER0000"),
    };
    let message = match args.get(1) {
        Some(d) => string_arg(d),
        None => "error raised by fn:error".to_owned(),
    };
    Err(Error::custom(code, message))
}
