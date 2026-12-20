//! Parse event consumers.

use std::borrow::Cow;

use nimloth_xdm::{AttributeType, Document, DocumentBuilder, QName, Result, UnparsedEntity};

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

/// The same with a value that can be a part of the text.
#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct AttributeRef<'a> {
    pub name: QName,
    pub value: Cow<'a, str>,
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
    /// What the parser calls instead of [`Sink::start_element`], for sinks that copy the values anyway.
    #[doc(hidden)]
    fn start_borrowed(
        &mut self,
        name: QName,
        namespaces: &[(Option<&str>, &str)],
        attributes: Vec<AttributeRef<'_>>,
    ) -> Result<()> {
        let owned = |a: AttributeRef<'_>| Attribute { name: a.name, value: a.value.into_owned(), ty: a.ty };
        self.start_element(name, namespaces, attributes.into_iter().map(owned).collect())
    }
    /// The matching end tag.
    fn end_element(&mut self) -> Result<()>;
    /// Character data (possibly split into several events).
    fn text(&mut self, text: &str) -> Result<()>;
    /// A comment.
    fn comment(&mut self, text: &str) -> Result<()>;
    /// A processing instruction.
    fn processing_instruction(&mut self, target: &str, data: &str) -> Result<()>;
    /// The element or processing instruction of the next event is at the top
    /// level of an external entity with this URI, which is its base URI.
    fn entity_base_uri(&mut self, uri: &str) -> Result<()> {
        let _ = uri;
        Ok(())
    }
    /// The line of the next element, if [`ParseOptions::line_numbers`] asks
    /// for it.
    fn line(&mut self, line: u32) {
        let _ = line;
    }
    /// An unparsed entity declared in the DTD.
    fn unparsed_entity(&mut self, name: &str, entity: UnparsedEntity) -> Result<()> {
        let _ = (name, entity);
        Ok(())
    }
    /// A reference to an entity that is not known was left out, since
    /// [`ParseOptions::skip_unknown_entities`] is set. Those in the value of
    /// an attribute come before its element.
    fn skipped_entity(&mut self, name: &str) -> Result<()> {
        let _ = name;
        Ok(())
    }
}

/// Builds an XDM document.
pub(crate) struct TreeSink {
    builder: DocumentBuilder,
    /// The base URI of the next node.
    entity_base: Option<String>,
    /// The line of the next element.
    line: Option<u32>,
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
        Self { builder, entity_base: None, line: None }
    }

    fn apply_entity_base(&mut self) {
        if let Some(uri) = self.entity_base.take() {
            let node = self.builder.last_node();
            self.builder.set_node_base_uri(node, &uri);
        }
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
        let borrowed = |a: Attribute| AttributeRef { name: a.name, value: Cow::Owned(a.value), ty: a.ty };
        self.start_borrowed(name, namespaces, attributes.into_iter().map(borrowed).collect())
    }

    fn start_borrowed(
        &mut self,
        name: QName,
        namespaces: &[(Option<&str>, &str)],
        attributes: Vec<AttributeRef<'_>>,
    ) -> Result<()> {
        self.builder.start_element(name, namespaces)?;
        self.apply_entity_base();
        if let Some(line) = self.line.take() {
            let node = self.builder.last_node();
            self.builder.set_line(node, line);
        }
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
        self.builder.processing_instruction(target, data)?;
        self.apply_entity_base();
        Ok(())
    }

    fn line(&mut self, line: u32) {
        self.line = Some(line);
    }

    fn entity_base_uri(&mut self, uri: &str) -> Result<()> {
        self.entity_base = Some(uri.to_owned());
        Ok(())
    }

    fn unparsed_entity(&mut self, name: &str, entity: UnparsedEntity) -> Result<()> {
        self.builder.unparsed_entity(name, entity);
        Ok(())
    }

    fn skipped_entity(&mut self, name: &str) -> Result<()> {
        self.builder.skipped_entity(name);
        Ok(())
    }
}
