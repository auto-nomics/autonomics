CREATE TABLE protocol_events (
    protocol_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    command_id TEXT NOT NULL,
    command_json TEXT NOT NULL,
    event_json TEXT NOT NULL,
    PRIMARY KEY (protocol_id, revision),
    UNIQUE (protocol_id, command_id)
);

-- Run requests whose terminal outcome is not yet recorded.
CREATE TABLE dispatches (
    run_id TEXT PRIMARY KEY,
    protocol_id TEXT NOT NULL,
    version_id TEXT NOT NULL
);
