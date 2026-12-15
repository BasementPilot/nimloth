//! Arena-based immutable node storage (XDM §6).
//!
//! A [`Document`] owns one tree whose nodes are stored contiguously in
//! document order (pre-order, with attributes directly after their owner
//! element). A node is identified by its document and a compact `u32`
//! index, which makes identity, document order and subtree membership
//! cheap: node `a` is an ancestor of `b` iff `a < b < a.end`.
//!
//! Namespace nodes are not materialized; the in-scope namespaces of an
//! element are computed from the declarations stored on it and its
//! ancestors. The namespace axis is therefore unsupported (XPath 3.1 makes
//! it optional, see §3.3.1.1).

mod axes;
mod builder;
mod document;
mod handle;

pub use axes::{Axis, AxisIter};
pub use builder::{AttributeType, DocumentBuilder, NodeHandle};
pub use document::{Document, NodeKind};
pub use handle::Node;
