use uuid::Uuid;

use super::node::ResearchNode;

/// Serializable form of a [`ResearchTree`](super::ResearchTree). Nodes are in
/// pre-order: each node's parent is its position in this list and precedes it.
/// Siblings have no order of their own and are listed by node ID, so equal
/// snapshots mean equal trees.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ResearchSnapshot {
    pub research_id: Uuid,
    pub nodes: Vec<SnapshotNode>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct SnapshotNode {
    pub parent: Option<usize>,
    pub node: ResearchNode,
}
