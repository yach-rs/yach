CREATE TABLE preserved_source_purged (
    ticket_id TEXT PRIMARY KEY NOT NULL
);

CREATE TABLE preserved_source_staging (
    ticket_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    execution_id TEXT,
    stage_number INTEGER,
    item_kind TEXT NOT NULL CHECK (item_kind IN ('patches', 'logs', 'tree')),
    state TEXT NOT NULL CHECK (state IN ('pending', 'complete', 'absent')),
    base TEXT,
    patch_count INTEGER CHECK (patch_count IS NULL OR patch_count >= 0),
    location TEXT,
    absence_reason TEXT,
    accepted_at INTEGER,
    source TEXT,
    PRIMARY KEY (ticket_id, item_kind, item_id),
    CHECK (item_kind = 'logs' OR (execution_id IS NOT NULL AND stage_number IS NOT NULL)),
    CHECK (item_kind != 'patches' OR item_id = execution_id),
    CHECK ((item_kind = 'tree') = (accepted_at IS NOT NULL)),
    CHECK ((state = 'absent') = (absence_reason IS NOT NULL)),
    CHECK ((state = 'complete') = (location IS NOT NULL))
);

CREATE UNIQUE INDEX preserved_source_tree_per_ticket
    ON preserved_source_staging(ticket_id)
    WHERE item_kind = 'tree' AND NOT (state = 'absent' AND absence_reason = 'superseded');
CREATE INDEX preserved_source_by_execution ON preserved_source_staging(execution_id);
