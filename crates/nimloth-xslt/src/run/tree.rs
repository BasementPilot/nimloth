//! Constructing nodes (§5.7, §5.7.3): the items of a sequence constructor
//! become the content of an element or document, or stay as they are.

use std::sync::Arc;

use nimloth_xdm::node::construct::annotated_attribute;
pub(crate) use nimloth_xdm::node::construct::{
    CopyMode, Tree, XSLT, XSLT_RESULT, check_copy, copy_alone, copy_to_document,
};
use nimloth_xdm::{DocumentBuilder, Item, LoneNode, Node, QName, Result, SchemaType, Sequence, WorkBudget};

use super::fork::Held;
use crate::output::ItemFlow;

/// Where instructions write their results.
pub(crate) enum Out {
    /// A sequence of items.
    Items(Vec<Item>),
    /// The content of a document or element under construction.
    Tree(Box<Tree>),
    /// A result that is a sequence and is written while it is constructed.
    Parts(Box<ItemFlow>),
    /// A sequence that waits until what comes before it is complete.
    Held(Held),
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

    pub fn is_empty(&self) -> bool {
        match self {
            Out::Items(items) => items.is_empty(),
            Out::Tree(tree) => tree.is_empty(),
            Out::Parts(flow) => flow.is_empty(),
            Out::Held(held) => held.items.is_empty(),
        }
    }

    /// The items written so far; those of a tree are its root.
    #[inline(never)]
    pub fn finish(self) -> Result<Sequence> {
        match self {
            Out::Items(items) => Ok(Sequence::from_vec(items)),
            Out::Tree(tree) => Ok(Sequence::one(Item::Node(tree.finish()?))),
            Out::Parts(flow) => Ok(flow.finish()?.0),
            Out::Held(held) => Ok(Sequence::from_vec(held.items)),
        }
    }

    /// The items, if they stay as they are.
    pub fn items_so_far(&self) -> Option<&[Item]> {
        match self {
            Out::Items(items) => Some(items),
            Out::Held(held) => Some(&held.items),
            Out::Tree(_) | Out::Parts(_) => None,
        }
    }

    /// Whether what is written need not stay in memory.
    pub fn is_passed_on(&self) -> bool {
        match self {
            Out::Items(_) => false,
            Out::Tree(tree) => tree.has_sink(),
            Out::Parts(_) | Out::Held(_) => true,
        }
    }

    pub fn item(&mut self, item: &Item, budget: &WorkBudget) -> Result<()> {
        match self {
            Out::Items(items) => {
                items.push(item.clone());
                Ok(())
            }
            Out::Tree(tree) => tree.item(item, budget),
            Out::Parts(flow) => flow.item(item),
            Out::Held(held) => held.push(item.clone()),
        }
    }

    /// Adds a node that is an item. Trees do not need one, they have its content.
    #[inline(never)]
    fn add(&mut self, node: Node) -> Result<()> {
        match self {
            Out::Items(items) => items.push(Item::Node(node)),
            Out::Tree(_) => {}
            Out::Parts(flow) => flow.item(&Item::Node(node))?,
            Out::Held(held) => held.push(Item::Node(node))?,
        }
        Ok(())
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
            Out::Tree(tree) => tree.text(text),
            _ => self.add(DocumentBuilder::lone(LoneNode::Text(text), base)?),
        }
    }

    /// A text node that is not escaped when it is serialized.
    pub fn unescaped_text(&mut self, text: &str) -> Result<()> {
        match self {
            Out::Tree(tree) => tree.unescaped_text(text),
            _ => self.add(DocumentBuilder::lone(LoneNode::UnescapedText(text), None)?),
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
            Out::Tree(tree) => tree.attribute(name, value, ty.cloned(), (false, false)),
            _ => {
                let node = DocumentBuilder::lone(LoneNode::Attribute(name, value), base)?;
                self.add(match ty {
                    Some(ty) => annotated_attribute(&node, ty)?,
                    None => node,
                })
            }
        }
    }

    pub fn namespace(&mut self, prefix: Option<&str>, uri: &str) -> Result<()> {
        match self {
            Out::Tree(tree) => tree.namespace(prefix, uri),
            _ => self.add(DocumentBuilder::lone(LoneNode::Namespace(prefix, uri), None)?),
        }
    }

    pub fn comment(&mut self, text: &str, base: Option<&str>) -> Result<()> {
        match self {
            Out::Tree(tree) => tree.comment(text),
            _ => self.add(DocumentBuilder::lone(LoneNode::Comment(text), base)?),
        }
    }

    pub fn processing_instruction(&mut self, name: &str, data: &str, base: Option<&str>) -> Result<()> {
        match self {
            Out::Tree(tree) => tree.processing_instruction(name, data),
            _ => self.add(DocumentBuilder::lone(LoneNode::ProcessingInstruction(name, data), base)?),
        }
    }
}
