CREATE TABLE protocol_events (
    protocol_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    command_id TEXT NOT NULL,
    command_json TEXT NOT NULL,
    event_json TEXT NOT NULL,
    PRIMARY KEY (protocol_id, revision),
    UNIQUE (protocol_id, command_id)
);
