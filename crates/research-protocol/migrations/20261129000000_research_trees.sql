-- Every tree that exists. Events and snapshots hang off this table, so
-- nothing can be recorded for a tree that was never created.
CREATE TABLE research_trees (
    research_id TEXT PRIMARY KEY
);

-- Every change ever made to a research tree, in the order it happened.
-- This log is the record of truth: a tree is whatever its events add up to.
CREATE TABLE research_events (
    seq         INTEGER PRIMARY KEY AUTOINCREMENT,
    research_id TEXT NOT NULL REFERENCES research_trees (research_id) ON DELETE CASCADE,
    event_json  TEXT NOT NULL,
    recorded_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX research_events_tree ON research_events (research_id, seq);

-- The tree as it stood after its event `seq`, so loading never needs a replay.
CREATE TABLE research_snapshots (
    research_id   TEXT PRIMARY KEY REFERENCES research_trees (research_id) ON DELETE CASCADE,
    seq           INTEGER NOT NULL,
    snapshot_json TEXT NOT NULL,
    FOREIGN KEY (research_id, seq)
        REFERENCES research_events (research_id, seq) ON DELETE CASCADE
);
