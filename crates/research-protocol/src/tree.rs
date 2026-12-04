//! The research plan: a rooted tree of questions and analyses, the changes
//! that shape it, and the snapshot form it is cached in.

pub mod core;
pub mod error;
pub mod event;
pub mod node;
pub mod snapshot;

pub use core::ResearchTree;
pub use event::TreeEvent;
pub use node::ResearchNode;
pub use snapshot::{ResearchSnapshot, SnapshotNode};
