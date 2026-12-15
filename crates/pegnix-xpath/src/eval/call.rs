//! Function calls: static calls of built-in functions and the view of the
//! dynamic context handed to function implementations.

use std::sync::Arc;

use pegnix_functions::{EvaluationLimits, FunctionContext, FunctionDefinition, strip_annotations};
use pegnix_xdm::{Error, Item, QName, Result, Sequence, WorkBudget};

use super::{Evaluator, Focus};
use crate::compile::ir::Ir;

/// The dynamic context as seen by a function implementation. It borrows the
/// evaluator so that higher-order functions can call function items.
pub(crate) struct CallContext<'c, 'a> {
    pub eval: &'c mut Evaluator<'a>,
    pub focus: Option<&'c Focus>,
}

impl FunctionContext for CallContext<'_, '_> {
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
        self.eval.env.limits
    }

    fn budget(&self) -> &WorkBudget {
        self.eval.env.budget
    }

    fn default_collation(&self) -> &str {
        self.eval.env.default_collation
    }

    fn static_base_uri(&self) -> Option<&str> {
        self.eval.env.base_uri
    }

    fn implicit_timezone(&self) -> i16 {
        self.eval.env.implicit_timezone
    }

    fn current_date_time(&self) -> &pegnix_xdm::atomic::DateTime {
        self.eval.env.current_date_time
    }

    fn call_function(&mut self, function: &Item, args: Vec<Sequence>) -> Result<Sequence> {
        self.eval.call_item(function, args)
    }

    fn lookup_function(&mut self, name: &QName, arity: usize) -> Result<Option<Item>> {
        self.eval.lookup_function(name, arity, self.focus)
    }

    fn collation_alias(&self, uri: &str) -> Option<&str> {
        self.eval.env.collations.get(uri).map(String::as_str)
    }

    fn resources(&self) -> Option<&pegnix_functions::Resources> {
        self.eval.env.resources
    }

    fn cached_document(&self, uri: &str) -> Option<pegnix_xdm::Node> {
        self.eval.env.documents.borrow().get(uri).cloned()
    }

    fn cache_document(&mut self, uri: &str, document: pegnix_xdm::Node) {
        self.eval.env.documents.borrow_mut().insert(uri.to_owned(), document);
    }

    fn trace(&mut self, value: &Sequence, label: Option<&str>) {
        if let Some(handler) = self.eval.env.trace {
            handler(value, label);
        }
    }

    fn resolve_prefix(&self, prefix: &str) -> Option<&str> {
        self.eval.env.namespaces.get(prefix).map(String::as_str)
    }

    fn schema(&self) -> Option<&dyn pegnix_xdm::SchemaComponents> {
        self.eval.env.schema.map(std::convert::AsRef::as_ref)
    }

    fn decimal_format(&self, name: Option<&QName>) -> Option<pegnix_functions::DecimalFormat> {
        match self.eval.env.decimal_formats.get(&name.cloned()) {
            Some(f) => Some(f.clone()),
            None if name.is_none() => Some(pegnix_functions::DecimalFormat::default()),
            None => None,
        }
    }
}

impl Evaluator<'_> {
    /// Converts arguments to a built-in function's parameter types.
    pub(super) fn convert_arguments(
        &self,
        function: &FunctionDefinition,
        values: Vec<Sequence>,
        spans: &[pegnix_xdm::Span],
    ) -> Result<Vec<Sequence>> {
        if function.is_unavailable() {
            return Ok(values);
        }
        let signature = function.signature();
        values
            .into_iter()
            .enumerate()
            .map(|(i, value)| match signature.param_type(i) {
                Some(ty) => self.convert(value, ty).map(|v| strip_annotations(v, ty)).map_err(|e| {
                    let e = if e.is("XPTY0004") {
                        Error::new("XPTY0004", format!("argument {} of {}: {}", i + 1, signature.name, e.message()))
                    } else {
                        e
                    };
                    match spans.get(i) {
                        Some(span) => e.with_span(*span),
                        None => e,
                    }
                }),
                None => Ok(value),
            })
            .collect()
    }

    /// Invokes a built-in function with converted arguments and a focus.
    pub(super) fn invoke_builtin(
        &mut self,
        function: &FunctionDefinition,
        values: &[Sequence],
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        let mut context = CallContext { eval: self, focus };
        function.invoke(&mut context, values)
    }

    pub(super) fn call(
        &mut self,
        function: &Arc<FunctionDefinition>,
        args: &[Ir],
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            values.push(self.eval(arg, focus)?);
        }
        let spans: Vec<_> = args.iter().map(|a| a.span).collect();
        let values = self.convert_arguments(function, values, &spans)?;
        self.invoke_builtin(function, &values, focus)
    }
}
