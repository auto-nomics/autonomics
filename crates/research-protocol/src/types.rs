use petgraph::{
    Direction,
    graph::{DiGraph, NodeIndex},
};
use uuid::Uuid;

/// A rooted research hierarchy. Edges point from parent to child.
/// NodeIndex identifies a node within this tree; node_id is its durable identity.
#[derive(Debug, Clone)]
pub struct ResearchTree {
    research_id: Uuid,
    root: NodeIndex,
    graph: DiGraph<ResearchNode, ()>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResearchNode {
    pub node_id: Uuid,
    pub title: String,
    pub description: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ResearchTreeError {
    #[error("parent node {0:?} does not exist")]
    ParentNotFound(NodeIndex),
    #[error("node ID {0} already exists in this research tree")]
    DuplicateNodeId(Uuid),
}

impl ResearchTree {
    pub fn new(research_id: Uuid, root: ResearchNode) -> Self {
        let mut graph = DiGraph::new();
        let root = graph.add_node(root);
        Self {
            research_id,
            root,
            graph,
        }
    }

    pub fn research_id(&self) -> Uuid {
        self.research_id
    }

    pub fn root(&self) -> NodeIndex {
        self.root
    }

    /// Read-only access for traversal and visualization.
    pub fn graph(&self) -> &DiGraph<ResearchNode, ()> {
        &self.graph
    }

    pub fn node(&self, index: NodeIndex) -> Option<&ResearchNode> {
        self.graph.node_weight(index)
    }

    /// Only fresh nodes can be attached, preserving a connected, acyclic tree
    /// with exactly one parent per non-root node.
    pub fn add_child(
        &mut self,
        parent: NodeIndex,
        node: ResearchNode,
    ) -> Result<NodeIndex, ResearchTreeError> {
        if self.graph.node_weight(parent).is_none() {
            return Err(ResearchTreeError::ParentNotFound(parent));
        }
        if self
            .graph
            .node_weights()
            .any(|existing| existing.node_id == node.node_id)
        {
            return Err(ResearchTreeError::DuplicateNodeId(node.node_id));
        }
        let child = self.graph.add_node(node);
        self.graph.add_edge(parent, child, ());
        Ok(child)
    }

    /// Child iteration follows petgraph's adjacency order.
    pub fn children(&self, parent: NodeIndex) -> impl Iterator<Item = NodeIndex> + '_ {
        self.graph.neighbors_directed(parent, Direction::Outgoing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: u128) -> ResearchNode {
        ResearchNode {
            node_id: Uuid::from_u128(id),
            title: "Analysis".into(),
            description: String::new(),
        }
    }

    #[test]
    fn adding_children_preserves_tree_and_rejects_invalid_insertions() {
        let mut tree = ResearchTree::new(Uuid::from_u128(1), node(2));
        let root = tree.root();
        let child = tree.add_child(root, node(3)).unwrap();
        tree.add_child(child, node(4)).unwrap();
        assert_eq!(tree.children(root).collect::<Vec<_>>(), vec![child]);
        assert!(!petgraph::algo::is_cyclic_directed(tree.graph()));
        assert_eq!(tree.graph().edge_count(), tree.graph().node_count() - 1);

        assert!(matches!(
            tree.add_child(root, node(3)),
            Err(ResearchTreeError::DuplicateNodeId(_))
        ));
        assert!(matches!(
            tree.add_child(NodeIndex::new(99), node(5)),
            Err(ResearchTreeError::ParentNotFound(_))
        ));
        assert_eq!(tree.graph().node_count(), 3);
    }
}
