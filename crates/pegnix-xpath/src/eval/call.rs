//! Static function calls.

use std::sync::Arc;

use pegnix_functions::{EvaluationLimits, FunctionContext, FunctionDefinition, convert_argument};
use pegnix_xdm::{Error, Item, Result, Sequence, namespaces};

use super::{Evaluator, Focus};
use crate::compile::ir::Ir;

/// The view of the dynamic context handed to function implementations.
struct CallContext<'a> {
    focus: Option<&'a Focus>,
    limits: &'a EvaluationLimits,
    base_uri: Option<&'a str>,
    implicit_timezone: i16,
    current_date_time: &'a pegnix_xdm::atomic::DateTime,
}

impl FunctionContext for CallContext<'_> {
    fn context_item(&self) -> Option<&Item> {
        self.focus.map(|f| &f.item)
    }

    fn context_position(&self) -> Option<usize> {
        self.focus.map(|f| f.position)
    }

    fn context_size(&self) -> Option<usize> {
        self.focus.map(|f| f.size)
    }

    fn limits(&self) -> &EvaluationLimits {
        self.limits
    }

    fn default_collation(&self) -> &str {
        namespaces::CODEPOINT_COLLATION
    }

    fn static_base_uri(&self) -> Option<&str> {
        self.base_uri
    }

    fn implicit_timezone(&self) -> i16 {
        self.implicit_timezone
    }

    fn current_date_time(&self) -> &pegnix_xdm::atomic::DateTime {
        self.current_date_time
    }
}

impl Evaluator<'_> {
    pub(super) fn call(
        &mut self,
        function: &Arc<FunctionDefinition>,
        args: &[Ir],
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        let signature = function.signature();
        let mut values = Vec::with_capacity(args.len());
        for (i, arg) in args.iter().enumerate() {
            let value = self.eval(arg, focus)?;
            let converted = match signature.param_type(i) {
                Some(ty) => convert_argument(value, ty).map_err(|e| {
                    if e.is("XPTY0004") {
                        Error::new("XPTY0004", format!("argument {} of {}: {}", i + 1, signature.name, e.message()))
                            .with_span(arg.span)
                    } else {
                        e.with_span(arg.span)
                    }
                })?,
                None => value,
            };
            values.push(converted);
        }
        let mut context = CallContext {
            focus,
            limits: self.env.limits,
            base_uri: self.env.base_uri,
            implicit_timezone: self.env.implicit_timezone,
            current_date_time: self.env.current_date_time,
        };
        function.invoke(&mut context, &values)
    }
}
