//! Arena-based immutable node storage (XDM §6).
//!
//! A [`Document`] owns one tree whose nodes are stored contiguously in
//! document order (pre-order, with attributes directly after their owner
//! element). A node is identified by its document and a compact `u32`
//! index, which makes identity, document order and subtree membership
//! cheap: node `a` is an ancestor of `b` iff `a < b < a.end`.
//!
//! Namespace nodes are not stored: the in-scope namespaces of an element are
//! computed from the declarations on it and its ancestors. The handle of a
//! namespace node consists of its element and the number of the declaration.
//!
//! The nodes of documents that are read piece by piece are in many small trees
//! (see `stream.rs`).

mod axes;
mod builder;
pub mod construct;
mod document;
mod handle;
mod stream;
mod tape;
mod texts;

pub use axes::{Axis, AxisIter};
pub use builder::{AttributeType, DocumentBuilder, LoneNode, NodeHandle, UnparsedEntity};
pub use document::{Document, NodeKind, WeakDocument};
pub use handle::Node;
pub use stream::{
    Again, Children, NodeEvent, NodeSource, Outline, Resume, StartEvent, StreamHandle, StreamedDocument, Typing, Watch,
};
