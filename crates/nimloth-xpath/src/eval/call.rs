//! Function calls: static calls of built-in functions and the view of the
//! dynamic context handed to function implementations.

use std::sync::Arc;

use nimloth_functions::{
    EvaluationLimits, FunctionContext, FunctionDefinition, convert_argument, convert_builtin_argument,
    strip_annotations,
};
use nimloth_xdm::{Error, Item, QName, Result, Sequence, WorkBudget};

use super::reading::takes_atoms;
use super::{Evaluator, Focus};
use crate::compile::ir::{Ir, IrKind};
use crate::compile::query::QueryIr;
use crate::expression::Evaluated;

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
        &self.eval.stat.default_collation
    }

    fn static_base_uri(&self) -> Option<&str> {
        self.eval.stat.base_uri.as_deref()
    }

    fn xml_version(&self) -> nimloth_xdm::XmlVersion {
        self.eval.stat.xml_version
    }

    fn implicit_timezone(&self) -> i16 {
        self.eval.env.implicit_timezone
    }

    fn clock(&self) -> &nimloth_functions::Clock {
        self.eval.env.clock
    }

    fn function_host(&self) -> Option<&dyn nimloth_functions::FunctionHost> {
        self.eval.env.functions.or_else(|| self.eval.env.shared_functions.map(|host| &**host as _))
    }

    fn shared_function_host(&self) -> Option<&nimloth_functions::SharedFunctionHost> {
        self.eval.env.shared_functions
    }

    fn call_function(&mut self, function: &Item, args: Vec<Sequence>) -> Result<Sequence> {
        self.eval.call_item(function, args)
    }

    fn lookup_function(&mut self, name: &QName, arity: usize) -> Result<Option<Item>> {
        self.eval.lookup_function(name, arity, self.focus)
    }

    fn collation_alias(&self, uri: &str) -> Option<&str> {
        self.eval.stat.collations.get(uri).map(String::as_str)
    }

    fn resources(&self) -> Option<&nimloth_functions::Resources> {
        self.eval.env.resources
    }

    fn cached_document(&self, uri: &str) -> Option<nimloth_xdm::Node> {
        self.eval.env.documents.cached(uri)
    }

    fn cache_document(&mut self, uri: &str, document: nimloth_xdm::Node) {
        self.eval.env.documents.cache(uri, document);
    }

    fn sibling_position(&self, node: &nimloth_xdm::Node) -> Result<usize> {
        self.eval.env.documents.sibling_position(node, self.eval.env.budget)
    }

    fn trace(&mut self, value: &Sequence, label: Option<&str>) {
        if let Some(handler) = self.eval.env.trace {
            handler(value, label);
        }
    }

    fn initial_item(&self) -> Option<&Item> {
        self.eval.initial.as_ref()
    }

    fn transformer(&self) -> Option<Arc<dyn nimloth_functions::Transformer>> {
        let own = self.eval.env.resources.and_then(nimloth_functions::Resources::transformer);
        match self.eval.env.host {
            Some(host) => host.transformer(own),
            None => own,
        }
    }

    fn module_loader(&self) -> Option<Arc<dyn nimloth_functions::ModuleLoader>> {
        let own = self.eval.env.resources.and_then(nimloth_functions::Resources::module_loader);
        match self.eval.env.host {
            Some(host) => host.module_loader(own),
            None => own,
        }
    }

    fn export(&self, value: Sequence) -> Result<Sequence> {
        match self.eval.env.host {
            Some(host) => host.export(value),
            None => Ok(value),
        }
    }

    fn host(&self) -> Option<std::rc::Rc<dyn std::any::Any>> {
        self.eval.env.host.map(|h| std::rc::Rc::clone(h).state())
    }

    fn prepare_document(&self, document: nimloth_xdm::Node) -> Result<nimloth_xdm::Node> {
        match self.eval.env.host {
            Some(h) => h.prepare_document(document),
            None => Ok(document),
        }
    }

    fn reads_text(&self, uri: &str, has_read: bool) -> Result<()> {
        self.eval.env.host.map_or(Ok(()), |host| host.reads_text(uri, has_read))
    }

    fn resolve_prefix(&self, prefix: &str) -> Option<&str> {
        self.eval.stat.namespaces.get(prefix).map(String::as_str)
    }

    fn schema(&self) -> Option<&dyn nimloth_xdm::SchemaComponents> {
        self.eval.stat.schema.as_deref()
    }

    fn decimal_format(&self, name: Option<&QName>) -> Option<&nimloth_functions::DecimalFormat> {
        match self.eval.stat.decimal_formats.get(&name.cloned()) {
            Some(f) => Some(f),
            None if name.is_none() => Some(nimloth_functions::DecimalFormat::standard()),
            None => None,
        }
    }
}

/// Calls with up to so many arguments keep them in their frame.
const FEW_ARGUMENTS: usize = 3;

impl Evaluator<'_> {
    /// Converts arguments to a built-in function's parameter types.
    pub(super) fn convert_arguments(
        &self,
        function: &FunctionDefinition,
        mut values: Vec<Sequence>,
        spans: &[nimloth_xdm::Span],
    ) -> Result<Vec<Sequence>> {
        self.convert_each(function, values.iter_mut().enumerate(), |i| spans.get(i).copied())?;
        Ok(values)
    }

    /// The same for values in their place, with their numbers. `span` is where an argument is.
    pub(super) fn convert_each<'v>(
        &self,
        function: &FunctionDefinition,
        values: impl Iterator<Item = (usize, &'v mut Sequence)>,
        span: impl Fn(usize) -> Option<nimloth_xdm::Span>,
    ) -> Result<()> {
        let signature = function.signature();
        // Functions of the host language keep user-defined types.
        let strip = |ty| move |v| if function.is_of_host() { v } else { strip_annotations(v, ty) };
        let convert = if function.is_of_host() { convert_argument } else { convert_builtin_argument };
        for (i, value) in values {
            let Some(ty) = signature.param_type(i) else { continue };
            *value =
                convert(std::mem::take(value), ty, self.env.limits, self.env.budget).map(strip(ty)).map_err(|e| {
                    let e = if e.is("XPTY0004") {
                        Error::new("XPTY0004", format!("argument {} of {}: {}", i + 1, signature.name, e.message()))
                    } else {
                        e
                    };
                    match span(i) {
                        Some(span) => e.with_span(span),
                        None => e,
                    }
                })?;
        }
        Ok(())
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

    /// Evaluates an expression up to a call of a numbered function whose
    /// result is that of the expression.
    pub(crate) fn eval_until_call(&mut self, ir: &Ir, focus: Option<&Focus>) -> Result<Evaluated> {
        let mut ir = ir;
        loop {
            ir = match &ir.kind {
                IrKind::If { condition, then_branch, else_branch } => {
                    self.spend(1)?;
                    let holds = self.ebv(condition, focus).map_err(|e| e.with_span(ir.span))?;
                    if holds { then_branch } else { else_branch }
                }
                IrKind::Let { slot, value, body } => {
                    self.spend(1)?;
                    let value = self.eval(value, focus)?;
                    self.set_local(*slot, value);
                    body
                }
                IrKind::Query(query) if matches!(**query, QueryIr::Switch { .. } | QueryIr::Typeswitch { .. }) => {
                    self.spend(1)?;
                    match self.chosen(query, focus).map_err(|e| e.with_span(ir.span))? {
                        Some(body) => body,
                        None => return Ok(Evaluated::Value(Sequence::empty())),
                    }
                }
                IrKind::Call { function, args } => {
                    let Some(number) = function.number() else { break };
                    self.spend(1)?;
                    let values = self.arguments(function, args, focus).map_err(|e| e.with_span(ir.span))?;
                    return Ok(Evaluated::Call(number, values));
                }
                _ => break,
            }
        }
        self.eval(ir, focus).map(Evaluated::Value)
    }

    #[inline(never)]
    pub(super) fn call(
        &mut self,
        function: &Arc<FunctionDefinition>,
        args: &[Ir],
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        if let [arg] = args {
            return self.call_with_one(function, arg, focus);
        }
        if let [all, wanted] = args {
            let name = function.name();
            if name.local_name() == "index-of" && name.namespace() == Some(nimloth_xdm::namespaces::FN) {
                return self.index_of(function, (all, wanted), focus);
            }
        }
        if (2..=FEW_ARGUMENTS).contains(&args.len()) {
            return self.call_with_few(function, args, focus);
        }
        let values = self.arguments(function, args, focus)?;
        self.invoke_builtin(function, &values, focus)
    }

    #[inline(never)]
    fn call_with_one(&mut self, function: &FunctionDefinition, arg: &Ir, focus: Option<&Focus>) -> Result<Sequence> {
        let value = self.argument(function, 0, arg, focus)?;
        let mut values = [value];
        self.convert_each(function, values.iter_mut().enumerate(), |_| Some(arg.span))?;
        self.invoke_builtin(function, &values, focus)
    }

    /// `fn:index-of`, with an index if the same sequence was searched before.
    #[inline(never)]
    fn index_of(
        &mut self,
        function: &FunctionDefinition,
        (all, wanted): (&Ir, &Ir),
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        let mut values = [self.argument(function, 0, all, focus)?, self.argument(function, 1, wanted, focus)?];
        if self.stat.collation.is_none() && !self.may_read() {
            let [items, value] = &values;
            if let [value] = value.as_slice() {
                if let Some(found) = self.env.documents.places.find(items, value, self.env.budget)? {
                    return Ok(found);
                }
            }
        }
        self.convert_each(function, values.iter_mut().enumerate(), |i| {
            Some(if i == 0 { all.span } else { wanted.span })
        })?;
        self.invoke_builtin(function, &values, focus)
    }

    /// The same for a few arguments, which need no memory.
    #[inline(never)]
    fn call_with_few(&mut self, function: &FunctionDefinition, args: &[Ir], focus: Option<&Focus>) -> Result<Sequence> {
        let mut values: [Sequence; FEW_ARGUMENTS] = Default::default();
        for (i, (arg, value)) in args.iter().zip(&mut values).enumerate() {
            *value = self.argument(function, i, arg, focus)?;
        }
        let values = values.get_mut(..args.len()).unwrap_or_default();
        self.convert_each(function, values.iter_mut().enumerate(), |i| args.get(i).map(|a| a.span))?;
        self.invoke_builtin(function, values, focus)
    }

    fn argument(
        &mut self,
        function: &FunctionDefinition,
        index: usize,
        arg: &Ir,
        focus: Option<&Focus>,
    ) -> Result<Sequence> {
        if self.may_read() && takes_atoms(function, index) {
            self.eval_atoms(arg, focus)
        } else {
            self.eval(arg, focus)
        }
    }

    /// The converted arguments of a call.
    #[inline(never)]
    fn arguments(
        &mut self,
        function: &FunctionDefinition,
        args: &[Ir],
        focus: Option<&Focus>,
    ) -> Result<Vec<Sequence>> {
        let mut values = Vec::with_capacity(args.len());
        for (i, arg) in args.iter().enumerate() {
            values.push(self.argument(function, i, arg, focus)?);
        }
        self.convert_each(function, values.iter_mut().enumerate(), |i| args.get(i).map(|a| a.span))?;
        Ok(values)
    }
}
