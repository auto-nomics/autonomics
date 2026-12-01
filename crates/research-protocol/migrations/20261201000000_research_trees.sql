-- The current state of each research tree, keyed by the tree's own ID.
CREATE TABLE research_trees (
    research_id TEXT PRIMARY KEY,
    snapshot_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
