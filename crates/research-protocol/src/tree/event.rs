//! Changes that can happen to a research tree. Kept in order, they are the
//! record of a tree: replaying them rebuilds it.

use uuid::Uuid;

use super::node::ResearchNode;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum TreeEvent {
    /// The tree was created, with this node as its root.
    Created { root_id: Uuid },
    /// A node was attached below `parent_id`.
    NodeAdded {
        parent_id: Uuid,
        node_id: Uuid,
        title: String,
        description: String,
    },
}

impl TreeEvent {
    pub fn node_added(parent_id: Uuid, node: &ResearchNode) -> Self {
        Self::NodeAdded {
            parent_id,
            node_id: node.node_id,
            title: node.title.clone(),
            description: node.description.clone(),
        }
    }
}
