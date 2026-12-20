//! Compiled queries.

use std::sync::Arc;

use nimloth_xdm::types::{ItemType, SequenceType};
use nimloth_xdm::{Error, Origin, QName, SchemaComponents};
use nimloth_xml::OutputParams;
use nimloth_xpath::CompiledExpression;
use nimloth_xpath::static_context::ModuleSource;
use nimloth_xsd::Schema;

/// A query with the modules it imports, or the modules that
/// `fn:load-xquery-module` loads.
#[derive(Default)]
pub(crate) struct Program {
    pub globals: Vec<Global>,
    pub functions: Vec<Function>,
    /// The query; library modules have none.
    pub body: Option<Code>,
    pub context_item: ContextItem,
    pub output: OutputParams,
    /// The schemas that the modules import.
    pub schemas: Vec<Schema>,
}

impl Program {
    /// The schema with these components.
    pub fn schema(&self, components: &Arc<dyn SchemaComponents>) -> Option<&Schema> {
        self.schemas.iter().find(|s| std::ptr::addr_eq(Arc::as_ptr(&s.components()), Arc::as_ptr(components)))
    }
}

/// An expression of a module.
pub(crate) struct Code {
    pub expression: CompiledExpression,
    /// What its external variables are, by index.
    pub variables: Vec<Reference>,
}

/// What a variable refers to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Reference {
    Parameter(usize),
    Global(usize),
}

/// A variable of a prolog.
pub(crate) struct Global {
    pub name: QName,
    pub ty: Option<SequenceType>,
    /// The value; external variables may have none.
    pub value: Option<Code>,
    pub external: bool,
    pub source: Arc<ModuleSource>,
    pub span: nimloth_xdm::Span,
}

/// A function of a prolog.
pub(crate) struct Function {
    pub name: QName,
    pub result: Option<SequenceType>,
    pub body: Code,
}

/// The declarations of the context item.
#[derive(Default)]
pub(crate) struct ContextItem {
    /// The types in all modules.
    pub types: Vec<ItemType>,
    pub value: Option<Code>,
    /// Whether the host can replace the value.
    pub external: bool,
}

/// Adds the place of an error in a module, if it has none yet.
pub(crate) fn locate(error: Error, source: &ModuleSource) -> Error {
    if error.origin().is_some() {
        return error;
    }
    let error = error.locate(&source.text);
    match (&source.uri, error.location()) {
        (Some(uri), Some(location)) => {
            let line = u32::try_from(location.line).ok();
            error.with_origin(&Arc::new(Origin { module: Some(Arc::clone(uri)), line, expression: None }))
        }
        _ => error,
    }
}
