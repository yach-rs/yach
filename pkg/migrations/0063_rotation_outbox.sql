CREATE TABLE rotation_outbox (
    rotation_id TEXT NOT NULL,
    peer TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0 CHECK (delivered IN (0, 1)),
    PRIMARY KEY (rotation_id, peer)
);
