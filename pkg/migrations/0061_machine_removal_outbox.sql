CREATE TABLE machine_removals (
    machine_id TEXT PRIMARY KEY NOT NULL,
    body_json TEXT NOT NULL,
    unbinding_json TEXT,
    local_applied INTEGER NOT NULL DEFAULT 0 CHECK (local_applied IN (0, 1)),
    state TEXT NOT NULL CHECK (state IN ('intent', 'removing', 'removed'))
);
CREATE TABLE removal_outbox (
    machine_id TEXT NOT NULL REFERENCES machine_removals(machine_id),
    peer TEXT NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0 CHECK (delivered IN (0, 1)),
    PRIMARY KEY (machine_id, peer)
);
