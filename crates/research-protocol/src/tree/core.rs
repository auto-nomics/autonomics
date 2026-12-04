//! A rooted research hierarchy and the operations that keep it a tree.

use petgraph::{
    Direction,
    graph::{DiGraph, NodeIndex},
};
use uuid::Uuid;

use super::{
    error::{Error, Result},
    event::TreeEvent,
    node::ResearchNode,
    snapshot::{ResearchSnapshot, SnapshotNode},
};

/// A rooted research hierarchy. Edges point from parent to child.
/// NodeIndex identifies a node within this tree; node_id is its durable identity.
#[derive(Debug, Clone)]
pub struct ResearchTree {
    research_id: Uuid,
    root: NodeIndex,
    graph: DiGraph<ResearchNode, ()>,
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

    /// A tree holding only an empty root node with the given durable ID.
    pub fn with_root(research_id: Uuid, root_id: Uuid) -> Self {
        Self::new(
            research_id,
            ResearchNode {
                node_id: root_id,
                title: String::new(),
                description: String::new(),
            },
        )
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

    /// The in-memory position of the node with this durable ID.
    pub fn index_of(&self, node_id: Uuid) -> Option<NodeIndex> {
        self.graph
            .node_indices()
            .find(|&index| self.graph[index].node_id == node_id)
    }

    /// Only fresh nodes can be attached, preserving a connected, acyclic tree
    /// with exactly one parent per non-root node.
    pub fn add_child(&mut self, parent: NodeIndex, node: ResearchNode) -> Result<NodeIndex> {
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

    /// The children of a node. Siblings have no order: the order yielded here
    /// is not significant, and may differ once the tree is stored and loaded.
    pub fn children(&self, parent: NodeIndex) -> impl Iterator<Item = NodeIndex> + '_ {
        self.graph.neighbors_directed(parent, Direction::Outgoing)
    }

    /// Apply one change to this tree. Returns the node the change added.
    pub fn apply(&mut self, event: &TreeEvent) -> Result<NodeIndex> {
        let TreeEvent::NodeAdded {
            parent_id,
            node_id,
            title,
            description,
        } = event
        else {
            return Err(Error::InvalidHistory {
                reason: "this tree already exists".into(),
            });
        };
        let parent = self
            .index_of(*parent_id)
            .ok_or_else(|| Error::InvalidHistory {
                reason: format!("parent node {parent_id} is not in the tree"),
            })?;
        self.add_child(
            parent,
            ResearchNode {
                node_id: *node_id,
                title: title.clone(),
                description: description.clone(),
            },
        )
    }

    /// Rebuild a tree from its history: the first event must be its creation,
    /// and every later one is applied in order.
    pub fn replay(research_id: Uuid, events: &[TreeEvent]) -> Result<Self> {
        let [TreeEvent::Created { root_id }, rest @ ..] = events else {
            return Err(Error::InvalidHistory {
                reason: "the first event must be the creation of the tree".into(),
            });
        };
        let mut tree = Self::with_root(research_id, *root_id);
        for event in rest {
            tree.apply(event)?;
        }
        Ok(tree)
    }

    /// The tree as a snapshot. Siblings appear in node ID order.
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
            // Siblings have no order, so they are written by node ID: the same
            // tree then always gives the same snapshot, however it was built.
            let mut children: Vec<_> = tree.children(index).collect();
            children.sort_unstable_by_key(|&child| tree.graph[child].node_id);
            for child in children {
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
    pub fn from_snapshot(snapshot: ResearchSnapshot) -> Result<Self> {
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

    /// Node IDs of a subtree, in no particular order.
    fn ids(tree: &ResearchTree, parent: NodeIndex) -> Vec<uuid::Uuid> {
        let mut ids: Vec<_> = tree
            .children(parent)
            .filter_map(|child| tree.node(child))
            .map(|node| node.node_id)
            .collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn adding_children_preserves_tree_and_rejects_invalid_insertions() {
        let mut tree = ResearchTree::new(Uuid::from_u128(1), node(2));
        let root = tree.root();
        let child = tree.add_child(root, node(3)).unwrap();
        tree.add_child(child, node(4)).unwrap();
        assert_eq!(ids(&tree, root), vec![Uuid::from_u128(3)]);
        let mut restored = ResearchTree::from_snapshot(tree.snapshot()).unwrap();
        assert_eq!(restored.snapshot(), tree.snapshot());
        tree.add_child(root, node(5)).unwrap();
        // Siblings have no order: the same pair must come back either way round.
        let siblings = vec![Uuid::from_u128(3), Uuid::from_u128(5)];
        assert_eq!(ids(&tree, root), siblings);
        restored = ResearchTree::from_snapshot(tree.snapshot()).unwrap();
        assert_eq!(ids(&restored, restored.root()), siblings);
        // However the siblings were added, the snapshot lists them by ID.
        let mut other = ResearchTree::new(Uuid::from_u128(1), node(2));
        other.add_child(other.root(), node(5)).unwrap();
        other.add_child(other.root(), node(3)).unwrap();
        assert_eq!(
            other.snapshot().nodes[1..]
                .iter()
                .map(|entry| entry.node.node_id)
                .collect::<Vec<_>>(),
            vec![Uuid::from_u128(3), Uuid::from_u128(5)]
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
        // A node is found by its durable ID, and an unknown ID is not found.
        let grandchild = tree.children(child).next().unwrap();
        assert_eq!(tree.index_of(Uuid::from_u128(4)), Some(grandchild));
        assert_eq!(tree.index_of(Uuid::from_u128(99)), None);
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

    #[test]
    fn replay_rebuilds_the_same_tree_and_rejects_broken_histories() {
        let research = Uuid::from_u128(1);
        let added =
            |parent: u128, id: u128| TreeEvent::node_added(Uuid::from_u128(parent), &node(id));
        let history = [
            TreeEvent::Created {
                root_id: Uuid::from_u128(2),
            },
            added(2, 3),
            added(3, 4),
            added(2, 5),
        ];
        let replayed = ResearchTree::replay(research, &history).unwrap();
        // The same changes applied one at a time give the same tree.
        let mut applied = ResearchTree::with_root(research, Uuid::from_u128(2));
        for event in &history[1..] {
            applied.apply(event).unwrap();
        }
        assert_eq!(replayed.snapshot(), applied.snapshot());
        let root = replayed.root();
        assert_eq!(replayed.node(root).unwrap().title, "");
        assert_eq!(
            ids(&replayed, root),
            vec![Uuid::from_u128(3), Uuid::from_u128(5)]
        );
        assert_eq!(
            replayed.index_of(Uuid::from_u128(4)).map(|index| replayed
                .node(index)
                .unwrap()
                .title
                .clone()),
            Some("Analysis".to_string())
        );

        for (broken, reason) in [
            (vec![], "the first event must be the creation"),
            (vec![added(2, 3)], "the first event must be the creation"),
            (vec![history[0].clone(), added(99, 3)], "parent node"),
            (
                vec![history[0].clone(), added(2, 3), added(2, 3)],
                "already exists",
            ),
            (
                vec![history[0].clone(), history[0].clone()],
                "already exists",
            ),
        ] {
            let error = ResearchTree::replay(research, &broken).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }
}
