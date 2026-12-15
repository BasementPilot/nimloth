//! Parse event consumers.

use pegnix_xdm::{AttributeType, Document, DocumentBuilder, QName, Result};

use crate::options::ParseOptions;

/// A namespace-resolved attribute.
#[derive(Clone, Debug)]
pub struct Attribute {
    /// The expanded name.
    pub name: QName,
    /// The normalized value.
    pub value: String,
    /// The type declared in the DTD (`xml:id` is always an ID).
    pub ty: AttributeType,
}

/// Receives parse events in document order.
pub trait Sink {
    /// An element start tag. `namespaces` are the declarations made on this
    /// element (prefix `None` for the default namespace).
    fn start_element(
        &mut self,
        name: QName,
        namespaces: &[(Option<&str>, &str)],
        attributes: Vec<Attribute>,
    ) -> Result<()>;
    /// The matching end tag.
    fn end_element(&mut self) -> Result<()>;
    /// Character data (possibly split into several events).
    fn text(&mut self, text: &str) -> Result<()>;
    /// A comment.
    fn comment(&mut self, text: &str) -> Result<()>;
    /// A processing instruction.
    fn processing_instruction(&mut self, target: &str, data: &str) -> Result<()>;
    /// An unparsed entity declared in the DTD.
    fn unparsed_entity(&mut self, name: &str) -> Result<()> {
        let _ = name;
        Ok(())
    }
}

/// Builds an XDM document.
pub(crate) struct TreeSink {
    builder: DocumentBuilder,
}

impl TreeSink {
    pub(crate) fn new(options: &ParseOptions) -> Self {
        let mut builder = DocumentBuilder::new();
        if let Some(uri) = &options.document_uri {
            builder.set_document_uri(uri);
        }
        if let Some(uri) = &options.base_uri {
            builder.set_base_uri(uri);
        }
        Self { builder }
    }

    pub(crate) fn finish(self) -> Result<Document> {
        self.builder.finish()
    }
}

impl Sink for TreeSink {
    fn start_element(
        &mut self,
        name: QName,
        namespaces: &[(Option<&str>, &str)],
        attributes: Vec<Attribute>,
    ) -> Result<()> {
        self.builder.start_element(name, namespaces)?;
        for a in attributes {
            self.builder.typed_attribute(a.name, &a.value, a.ty)?;
        }
        Ok(())
    }

    fn end_element(&mut self) -> Result<()> {
        self.builder.end_element()
    }

    fn text(&mut self, text: &str) -> Result<()> {
        self.builder.text(text);
        Ok(())
    }

    fn comment(&mut self, text: &str) -> Result<()> {
        self.builder.comment(text)
    }

    fn processing_instruction(&mut self, target: &str, data: &str) -> Result<()> {
        self.builder.processing_instruction(target, data)
    }

    fn unparsed_entity(&mut self, name: &str) -> Result<()> {
        self.builder.unparsed_entity(name);
        Ok(())
    }
}
