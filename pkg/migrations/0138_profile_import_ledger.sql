CREATE TABLE profile_import_ledger (
    kind TEXT NOT NULL,
    source_id TEXT NOT NULL,
    local_id TEXT,
    PRIMARY KEY (kind, source_id)
);
