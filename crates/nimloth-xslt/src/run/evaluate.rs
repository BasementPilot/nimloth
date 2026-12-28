//! `xsl:evaluate` (§10.4).

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use nimloth_functions::FunctionLibrary;
use nimloth_xdm::{AtomicValue, Error, ErrorCategory, Item, QName, Result, Sequence};
use nimloth_xpath::{Focus, PreparedContext, StaticContext};

use super::tree::Out;
use super::{Cx, Frame, Runtime, is_fatal};
use crate::ir::*;

impl Runtime {
    #[inline(never)]
    pub(super) fn evaluate(self: &Rc<Self>, i: &Evaluate, cx: &Cx, frame: &mut Frame, out: &mut Out) -> Result<()> {
        if !self.evaluate_enabled {
            return Err(Error::new("XTDE3175", "xsl:evaluate is disabled"));
        }
        let (compiled, focus, values) = self.evaluation(i, cx, frame)?;
        let initial = focus.as_ref().map(|f| f.item.clone());
        let host: Rc<dyn nimloth_xpath::Host> = Rc::clone(self) as Rc<dyn nimloth_xpath::Host>;
        let previous = self.current.replace(Cx::of_function(None).dynamic);
        let package = self.package.replace(i.package);
        let result = compiled.evaluate_hosted(&self.xpath, &host, focus.as_ref(), initial.as_ref(), &|index| {
            Ok(values.get(index).cloned().unwrap_or_default())
        });
        self.current.replace(previous);
        self.package.set(package);
        let mut value = result?;
        if let Some(ty) = &i.ty {
            value = self.convert(value, ty, "XPTY0004")?;
        }
        out.sequence(&value, self.budget())
    }

    /// The expression, its focus and the values of its variables.
    #[inline(never)]
    fn evaluation(
        self: &Rc<Self>,
        i: &Evaluate,
        cx: &Cx,
        frame: &mut Frame,
    ) -> Result<(Box<nimloth_xpath::CompiledExpression>, Option<Focus>, Vec<Sequence>)> {
        let source = match &*self.atomize(&self.eval(&i.xpath, cx, frame)?)? {
            [one] if one.plain().as_str().is_some() => one.string_value(),
            _ => return Err(Error::new("XPTY0004", "the attribute xpath must yield a single string")),
        };
        let context = self.target_context(i, cx, frame)?;
        let focus = match &i.context_item {
            None => None,
            Some(item) => match self.eval(item, cx, frame)?.as_slice() {
                [] => None,
                [item] => Some(Focus::on(item.clone())),
                _ => return Err(Error::new("XTTE3210", "there is more than one context item")),
            },
        };
        let mut variables: HashMap<QName, Sequence> = HashMap::new();
        for param in &i.params {
            variables.insert(param.name.clone(), self.value(&param.value, cx, frame)?);
        }
        if let Some(map) = &i.with_params {
            let value = self.eval(map, cx, frame)?;
            let [Item::Map(map)] = value.as_slice() else {
                return Err(Error::new("XTTE3165", "the value of with-params is not a map"));
            };
            for (key, value) in map.entries() {
                let AtomicValue::QName(name) = key.plain() else {
                    return Err(Error::new("XTTE3165", "a key of with-params is not a QName"));
                };
                variables.insert(name.clone(), value.clone());
            }
        }
        let compiled = PreparedContext::new(context)
            .compile(&source, self.budget(), &|name| variables.contains_key(name))
            .map_err(|e| match e.category() {
                _ if is_fatal(&e) => e,
                ErrorCategory::Static => {
                    Error::new("XTDE3160", format!("'{source}' is not a valid expression: {}", e.message()))
                }
                _ => e,
            })?;
        // Functions of the expression can be called where the instruction is long over.
        if let Xp::Expression(source, ..) = &i.xpath {
            if let Some(origin) = source.origin() {
                compiled.set_origin(Arc::clone(origin));
            }
        }
        let values: Vec<Sequence> =
            compiled.external_variables().iter().map(|n| variables.get(n).cloned().unwrap_or_default()).collect();
        Ok((Box::new(compiled), focus, values))
    }

    /// The functions of the package for all its expressions: there can be many of them.
    fn evaluation_library(&self, package: usize) -> Result<Arc<FunctionLibrary>> {
        if let Some(known) = self.evaluation_libraries.borrow().get(&package) {
            return Ok(Arc::clone(known));
        }
        let library = Arc::new(crate::functions::evaluation_library(&self.program, package)?);
        self.evaluation_libraries.borrow_mut().insert(package, Arc::clone(&library));
        Ok(library)
    }

    /// The static context of the expression (§10.4.1).
    fn target_context(self: &Rc<Self>, i: &Evaluate, cx: &Cx, frame: &Frame) -> Result<StaticContext> {
        let mut context = i.context.0.context().clone();
        context.set_compatible(false);
        if let Some(node) = &i.namespace_context {
            let value = self.eval(node, cx, frame)?;
            let [Item::Node(node)] = value.as_slice() else {
                return Err(Error::new("XTTE3170", "the value of namespace-context is not a single node"));
            };
            let element =
                if node.kind() == nimloth_xdm::NodeKind::Element { Some(node.clone()) } else { node.parent() };
            context.clear_namespaces();
            context.set_default_element_namespace(None);
            for (prefix, uri) in element.iter().flat_map(|e| e.in_scope_namespaces()) {
                match prefix.as_deref() {
                    Some("xml") => {}
                    Some(prefix) => context.declare_namespace(prefix, &uri)?,
                    None => context.set_default_element_namespace(Some(&uri)),
                }
            }
        }
        if let Some(base) = self.optional_avt(&i.base, cx, frame)? {
            context.set_base_uri(Some(&base));
        }
        let aware = match self.optional_avt(&i.schema_aware, cx, frame)? {
            None => false,
            Some(value) => crate::syntax::boolean(&value)
                .ok_or_else(|| Error::new("XTDE0030", format!("'{value}' is not permitted for schema-aware")))?,
        };
        if !aware {
            context.set_schema(None);
        }
        context.set_functions(self.evaluation_library(i.package)?);
        Ok(context)
    }
}
