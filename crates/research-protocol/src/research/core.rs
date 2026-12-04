//! A research tree together with the service that records its changes.

use std::sync::Arc;

use petgraph::{
    dot::{Config, Dot},
    graph::NodeIndex,
};
use uuid::Uuid;

use crate::storage::error::Error as StorageError;
use crate::tree::{ResearchNode, ResearchTree, TreeEvent, error::Error as TreeError};

use super::{ResearchService, error::Result};

/// A stored research tree being worked on. It remembers which event of the
/// tree it reflects, which is what lets a stale change be refused.
pub struct Research {
    tree: ResearchTree,
    seq: u64,
    service: Arc<ResearchService>,
}

impl Research {
    /// Create a tree holding only an empty root node.
    pub async fn create(service: Arc<ResearchService>, research_id: Uuid) -> Result<Self> {
        service.create(research_id).await?;
        Self::load(service, research_id).await
    }

    /// The current state of a stored tree.
    pub async fn load(service: Arc<ResearchService>, research_id: Uuid) -> Result<Self> {
        let (tree, seq) = service
            .get(research_id)
            .await?
            .ok_or(StorageError::TreeNotFound { research_id })?;
        Ok(Self { tree, seq, service })
    }

    /// The tree as a Graphviz DOT document: one node per plan node, labelled
    /// by its title, and one edge from each parent to each child.
    pub fn viz_tree(&self) -> String {
        format!(
            "{:?}",
            Dot::with_attr_getters(
                self.tree.graph(),
                &[Config::NodeNoLabel, Config::EdgeNoLabel],
                &|_, _| String::new(),
                &|_, node| format!("label = {}", quoted(&node.1.title)),
            )
        )
    }

    /// Attach a node below `parent`. The change is recorded first; the tree
    /// in memory only changes once that has succeeded, so the two always
    /// agree. Fails when the tree has changed since this handle was loaded:
    /// load it again to pick up the newer events.
    pub async fn add_child(&mut self, parent: NodeIndex, node: ResearchNode) -> Result<NodeIndex> {
        let parent_id = self
            .tree
            .node(parent)
            .map(|node| node.node_id)
            .ok_or(TreeError::ParentNotFound { parent })?;
        let event = TreeEvent::node_added(parent_id, &node);
        self.seq = self
            .service
            .add_node(self.tree.research_id(), self.seq, &event)
            .await?;
        self.tree.apply(&event).map_err(Into::into)
    }
}

/// A DOT string literal. JSON string escaping covers the characters that
/// would otherwise end the label early.
fn quoted(text: &str) -> String {
    serde_json::to_string(text).expect("a string always serializes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::research::{
        Error,
        testing::{node, service},
    };

    #[tokio::test]
    async fn viz_tree_draws_every_node_once_under_its_parent() {
        let (_directory, service) = service().await;
        let mut research = Research::create(service, Uuid::from_u128(1)).await.unwrap();
        let root = research.tree.root();
        let a = research.add_child(root, node(2, "A")).await.unwrap();
        research.add_child(root, node(3, "B")).await.unwrap();
        research.add_child(a, node(4, "A1")).await.unwrap();

        let dot = research.viz_tree();
        assert!(
            dot.starts_with("digraph {\n") && dot.ends_with("}\n"),
            "{dot}"
        );
        // One labelled line per node; the generated root has an empty title.
        for line in [
            "0 [ label = \"\"]\n",
            "1 [ label = \"A\"]\n",
            "2 [ label = \"B\"]\n",
            "3 [ label = \"A1\"]\n",
        ] {
            assert!(dot.contains(&format!("    {line}")), "{dot}");
        }
        assert_eq!(dot.lines().filter(|line| line.contains("label")).count(), 4);
        // Nodes are numbered in the order they were added.
        for edge in ["    0 -> 1 [ ]", "    0 -> 2 [ ]", "    1 -> 3 [ ]"] {
            assert!(dot.contains(edge), "{dot}");
        }
        assert_eq!(dot.lines().filter(|line| line.contains("->")).count(), 3);
    }

    #[tokio::test]
    async fn append_new_node() {
        let (_directory, service) = service().await;
        let research_id = Uuid::from_u128(1);
        let mut research = Research::create(service.clone(), research_id)
            .await
            .unwrap();

        // The node is stored, and is what a later reader sees under the root.
        let root = research.tree.root();
        let child = research.add_child(root, node(2, "A")).await.unwrap();
        let reloaded = Research::load(service.clone(), research_id).await.unwrap();
        assert_eq!(reloaded.tree.snapshot(), research.tree.snapshot());
        assert_eq!(reloaded.seq, research.seq);
        assert_eq!(
            reloaded
                .tree
                .children(reloaded.tree.root())
                .collect::<Vec<_>>(),
            vec![child]
        );
        assert_eq!(reloaded.tree.node(child).unwrap().title, "A");

        // A node the tree rejects is neither stored nor kept.
        let before = research.seq;
        assert!(matches!(
            research.add_child(root, node(2, "duplicate")).await,
            Err(Error::Tree(TreeError::DuplicateNodeId { .. }))
        ));
        assert!(matches!(
            research
                .add_child(NodeIndex::new(99), node(3, "orphan"))
                .await,
            Err(Error::Tree(TreeError::ParentNotFound { .. }))
        ));
        assert_eq!(
            (research.tree.graph().node_count(), research.seq),
            (2, before)
        );
        assert_eq!(
            service
                .get_at(research_id, before)
                .await
                .unwrap()
                .unwrap()
                .graph()
                .node_count(),
            2
        );
    }

    #[tokio::test]
    async fn a_stale_handle_cannot_overwrite_a_newer_change() {
        let (_directory, service) = service().await;
        let research_id = Uuid::from_u128(1);
        let mut first = Research::create(service.clone(), research_id)
            .await
            .unwrap();
        let mut second = Research::load(service.clone(), research_id).await.unwrap();

        first
            .add_child(first.tree.root(), node(2, "from first"))
            .await
            .unwrap();
        // The second handle never saw that event, so its change is refused
        // and its tree is left as it was.
        assert!(matches!(
            second
                .add_child(second.tree.root(), node(3, "from second"))
                .await,
            Err(Error::Storage(StorageError::RevisionConflict { .. }))
        ));
        assert_eq!(second.tree.graph().node_count(), 1);
        // Loading again picks up the newer events and the change goes through.
        let mut second = Research::load(service.clone(), research_id).await.unwrap();
        second
            .add_child(second.tree.root(), node(3, "from second"))
            .await
            .unwrap();
        assert_eq!(second.tree.graph().node_count(), 3);
        assert_eq!(
            Research::load(service, research_id)
                .await
                .unwrap()
                .tree
                .graph()
                .node_count(),
            3
        );
    }

    #[tokio::test]
    async fn a_tree_that_was_never_created_refuses_every_change() {
        let (_directory, service) = service().await;
        let research_id = Uuid::from_u128(1);
        let mut research = Research {
            tree: ResearchTree::with_root(research_id, Uuid::from_u128(10)),
            seq: 0,
            service: service.clone(),
        };
        assert!(matches!(
            research
                .add_child(research.tree.root(), node(11, "A"))
                .await,
            Err(Error::Storage(StorageError::TreeNotFound { .. }))
        ));
        assert_eq!(research.tree.graph().node_count(), 1);
        assert!(service.get(research_id).await.unwrap().is_none());
    }
}
