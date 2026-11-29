//! The research plan: a rooted tree of questions and analyses, and the
//! snapshot form a registered version freezes it in.

pub mod error;

use petgraph::{
    Direction,
    graph::{DiGraph, NodeIndex},
};
use uuid::Uuid;

use error::Error;

/// Serializable form of a [`ResearchTree`]. Nodes are in stable pre-order:
/// each node's parent is its position in this list and precedes it, and
/// siblings keep their creation order.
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

/// A rooted research hierarchy. Edges point from parent to child.
/// NodeIndex identifies a node within this tree; node_id is its durable identity.
#[derive(Debug, Clone)]
pub struct ResearchTree {
    research_id: Uuid,
    root: NodeIndex,
    graph: DiGraph<ResearchNode, ()>,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ResearchNode {
    pub node_id: Uuid,
    pub title: String,
    pub description: String,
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
    pub fn add_child(&mut self, parent: NodeIndex, node: ResearchNode) -> error::Result<NodeIndex> {
        if self.graph.node_weight(parent).is_none() {
            return Err(Error::ParentNotFound { parent });
        }
        if self
            .graph
            .node_weights()
            .any(|existing| existing.node_id == node.node_id)
        {
            return Err(Error::DuplicateNodeId {
                node_id: node.node_id,
            });
        }
        let child = self.graph.add_node(node);
        self.graph.add_edge(parent, child, ());
        Ok(child)
    }

    /// Children in creation order (petgraph's adjacency lists are LIFO).
    pub fn children(&self, parent: NodeIndex) -> impl Iterator<Item = NodeIndex> + '_ {
        let mut children: Vec<_> = self
            .graph
            .neighbors_directed(parent, Direction::Outgoing)
            .collect();
        children.reverse();
        children.into_iter()
    }

    pub fn snapshot(&self) -> ResearchSnapshot {
        fn visit(
            tree: &ResearchTree,
            index: NodeIndex,
            parent: Option<usize>,
            nodes: &mut Vec<SnapshotNode>,
        ) {
            let position = nodes.len();
            nodes.push(SnapshotNode {
                parent,
                node: tree.graph[index].clone(),
            });
            for child in tree.children(index) {
                visit(tree, child, Some(position), nodes);
            }
        }
        let mut nodes = Vec::new();
        visit(self, self.root, None, &mut nodes);
        ResearchSnapshot {
            research_id: self.research_id,
            nodes,
        }
    }

    /// Rebuild the tree, rejecting anything that is not a single rooted tree:
    /// a parent must precede its child, which makes the graph connected and
    /// acyclic by construction.
    pub fn from_snapshot(snapshot: ResearchSnapshot) -> error::Result<Self> {
        let invalid = |reason: &str| {
            Err(Error::InvalidSnapshot {
                reason: reason.into(),
            })
        };
        let [root, rest @ ..] = snapshot.nodes.as_slice() else {
            return invalid("a snapshot needs a root node");
        };
        if root.parent.is_some() {
            return invalid("the first node must be the root");
        }
        let mut tree = Self::new(snapshot.research_id, root.node.clone());
        let mut index = vec![tree.root()];
        for SnapshotNode { parent, node } in rest {
            let parent = parent.ok_or_else(|| Error::InvalidSnapshot {
                reason: "a non-root node has no parent".into(),
            })?;
            let parent = *index.get(parent).ok_or_else(|| Error::InvalidSnapshot {
                reason: "a parent must precede its child".into(),
            })?;
            let child = tree.add_child(parent, node.clone())?;
            index.push(child);
        }
        Ok(tree)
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
        let mut restored = ResearchTree::from_snapshot(tree.snapshot()).unwrap();
        assert_eq!(restored.snapshot(), tree.snapshot());
        let second = tree.add_child(root, node(5)).unwrap();
        assert_eq!(tree.children(root).collect::<Vec<_>>(), vec![child, second]);
        restored = ResearchTree::from_snapshot(tree.snapshot()).unwrap();
        assert_eq!(
            restored.children(restored.root()).collect::<Vec<_>>().len(),
            2
        );
        assert!(!petgraph::algo::is_cyclic_directed(tree.graph()));
        assert_eq!(tree.graph().edge_count(), tree.graph().node_count() - 1);

        assert!(matches!(
            tree.add_child(root, node(3)),
            Err(Error::DuplicateNodeId { .. })
        ));
        assert!(matches!(
            tree.add_child(NodeIndex::new(99), node(5)),
            Err(Error::ParentNotFound { .. })
        ));
        assert_eq!(tree.graph().node_count(), 4);
        let mut corrupted = tree.snapshot();
        for position in 0..corrupted.nodes.len() {
            let node = &mut corrupted.nodes[position];
            match position {
                0 => node.parent = Some(0),
                1 => node.parent = None,
                2 => node.parent = Some(3),
                _ => node.node.node_id = Uuid::from_u128(2),
            }
            assert!(ResearchTree::from_snapshot(corrupted.clone()).is_err());
        }
        assert!(
            ResearchTree::from_snapshot(ResearchSnapshot {
                research_id: Uuid::from_u128(1),
                nodes: Vec::new(),
            })
            .is_err()
        );
    }
}
