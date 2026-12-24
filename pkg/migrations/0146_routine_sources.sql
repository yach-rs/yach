ALTER TABLE project_tasks ADD COLUMN source_binding TEXT
    CHECK (source_binding IS NULL OR (schedule = '' AND event_selector IS NULL));

-- Serialized activation: awaiting_acknowledgement, activating, or active.
-- Activating carries its acknowledgement proof, routine id, generation and revision;
-- consumers must compare that identity and pair before completing activation.
ALTER TABLE project_tasks ADD COLUMN source_activation TEXT
    CHECK (source_activation IS NULL OR source_binding IS NOT NULL);
ALTER TABLE project_tasks ADD COLUMN handoff_prepared_revision INTEGER;

-- Released rows retain their high-water pair even when the routine is removed.
CREATE TABLE routine_source_projections (
    source_kind TEXT NOT NULL,
    receiving_machine_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    routine_id TEXT NOT NULL,
    source_filter TEXT NOT NULL,
    owner_machine_id TEXT NOT NULL,
    definition_revision INTEGER NOT NULL,
    high_water_generation INTEGER NOT NULL,
    high_water_revision INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('live', 'released')),
    cutover_pending_owner TEXT,
    -- The owner that requested the last owner change, retained after Confirm for replay.
    cutover_origin_owner TEXT,
    PRIMARY KEY (source_kind, receiving_machine_id, source_id, routine_id)
) STRICT;

CREATE TABLE routine_source_claims (
    source_kind TEXT NOT NULL,
    receiving_machine_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    routine_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'started', 'not_admitted', 'not_delivered', 'unknown')),
    execution_id TEXT,
    reason_class TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (source_kind, receiving_machine_id, source_id, event_id, routine_id),
    CHECK ((state = 'started') = (execution_id IS NOT NULL)),
    CHECK ((state = 'not_admitted') = (reason_class IS NOT NULL))
) STRICT;

CREATE TABLE routine_source_retirements (
    project_id TEXT NOT NULL,
    routine_id TEXT NOT NULL,
    source_kind TEXT NOT NULL,
    receiving_machine_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    source_binding TEXT NOT NULL,
    generation INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    PRIMARY KEY (routine_id, source_kind, receiving_machine_id, source_id)
) STRICT;
