//! Constructing nodes (§5.7, §5.7.3): the items of a sequence constructor
//! become the content of an element or document, or stay as they are.

use std::sync::Arc;

use pegnix_xdm::node::construct::annotated_attribute;
pub(crate) use pegnix_xdm::node::construct::{
    CopyMode, Tree, XSLT, XSLT_RESULT, check_copy, copy_alone, copy_to_document,
};
use pegnix_xdm::{DocumentBuilder, Item, LoneNode, QName, Result, SchemaType, Sequence, WorkBudget};

/// Where instructions write their results.
pub(crate) enum Out {
    /// A sequence of items.
    Items(Vec<Item>),
    /// The content of a document or element under construction.
    Tree(Box<Tree>),
}

impl Out {
    pub fn items() -> Self {
        Out::Items(Vec::new())
    }

    /// A document node under construction.
    #[inline(never)]
    pub fn document(base: Option<&str>) -> Self {
        Out::Tree(Box::new(Tree::new(base, true, &XSLT)))
    }

    /// A result of the transformation that becomes a tree.
    pub fn result(base: Option<&str>) -> Self {
        Out::Tree(Box::new(Tree::new(base, true, &XSLT_RESULT)))
    }

    /// A tree for an element under construction.
    #[inline(never)]
    pub fn element(base: Option<&str>) -> Self {
        Out::Tree(Box::new(Tree::new(base, false, &XSLT)))
    }

    /// The items written so far; those of a tree are its root.
    #[inline(never)]
    pub fn finish(self) -> Result<Sequence> {
        match self {
            Out::Items(items) => Ok(Sequence::from_vec(items)),
            Out::Tree(tree) => Ok(Sequence::one(Item::Node(tree.finish()?))),
        }
    }

    pub fn item(&mut self, item: &Item, budget: &WorkBudget) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(item.clone());
                Ok(())
            }
            Out::Tree(tree) => tree.item(item, budget),
        }
    }

    pub fn sequence(&mut self, value: &Sequence, budget: &WorkBudget) -> Result<()> {
        budget.spend_items(value.len())?;
        for item in value.iter() {
            self.item(item, budget)?;
        }
        Ok(())
    }

    /// A text node; one without characters vanishes in a tree.
    pub fn text(&mut self, text: &str, base: Option<&str>) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(Item::Node(DocumentBuilder::lone(LoneNode::Text(text), base)?));
                Ok(())
            }
            Out::Tree(tree) => tree.text(text),
        }
    }

    /// A text node that is not escaped when it is serialized.
    pub fn unescaped_text(&mut self, text: &str) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(Item::Node(DocumentBuilder::lone(LoneNode::UnescapedText(text), None)?));
                Ok(())
            }
            Out::Tree(tree) => tree.unescaped_text(text),
        }
    }

    pub fn attribute(
        &mut self,
        name: &QName,
        value: &str,
        ty: Option<&Arc<SchemaType>>,
        base: Option<&str>,
    ) -> Result<()> {
        match self {
            Out::Items(items) => {
                let node = DocumentBuilder::lone(LoneNode::Attribute(name, value), base)?;
                let node = match ty {
                    Some(ty) => annotated_attribute(&node, ty)?,
                    None => node,
                };
                items.push(Item::Node(node));
                Ok(())
            }
            Out::Tree(tree) => tree.attribute(name, value, ty.cloned(), (false, false)),
        }
    }

    pub fn namespace(&mut self, prefix: Option<&str>, uri: &str) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(Item::Node(DocumentBuilder::lone(LoneNode::Namespace(prefix, uri), None)?));
                Ok(())
            }
            Out::Tree(tree) => tree.namespace(prefix, uri),
        }
    }

    pub fn comment(&mut self, text: &str, base: Option<&str>) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(Item::Node(DocumentBuilder::lone(LoneNode::Comment(text), base)?));
                Ok(())
            }
            Out::Tree(tree) => tree.comment(text),
        }
    }

    pub fn processing_instruction(&mut self, name: &str, data: &str, base: Option<&str>) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(Item::Node(DocumentBuilder::lone(LoneNode::ProcessingInstruction(name, data), base)?));
                Ok(())
            }
            Out::Tree(tree) => tree.processing_instruction(name, data),
        }
    }
}
