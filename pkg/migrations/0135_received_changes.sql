CREATE TABLE received_changes (
    collective_domain_id TEXT NOT NULL,
    change_id TEXT NOT NULL,
    descriptor BLOB NOT NULL,
    envelopes BLOB NOT NULL,
    committed_height INTEGER NOT NULL,
    pin_name TEXT NOT NULL,
    cache_state TEXT NOT NULL CHECK (cache_state IN ('pending', 'ready')),
    seen INTEGER NOT NULL DEFAULT 0 CHECK (seen IN (0, 1)),
    PRIMARY KEY (collective_domain_id, change_id)
);
