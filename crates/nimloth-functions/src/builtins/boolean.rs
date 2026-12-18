//! Boolean functions (F&O 3.1 §7).

use nimloth_xdm::{Result, Sequence};

use super::Registrar;
use super::util::boolean;
use crate::context::FunctionContext;

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("true", &[], "xs:boolean", |_, _| boolean(true));
    r.add("false", &[], "xs:boolean", |_, _| boolean(false));
    r.add("boolean", &["item()*"], "xs:boolean", fn_boolean);
    r.add("not", &["item()*"], "xs:boolean", fn_not);
}

fn fn_boolean(_: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
    boolean(args[0].effective_boolean_value()?)
}

fn fn_not(_: &mut dyn FunctionContext, args: &[Sequence]) -> Result<Sequence> {
    boolean(!args[0].effective_boolean_value()?)
}
