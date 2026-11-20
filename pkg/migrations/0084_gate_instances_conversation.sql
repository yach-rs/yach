CREATE TABLE gate_instances_new (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    project_id TEXT NOT NULL,
    selection_json TEXT NOT NULL,
    flow_id TEXT,
    execution_id TEXT,
    work_completed INTEGER NOT NULL CHECK (work_completed IN (0, 1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, stage_number),
    CHECK ((flow_id IS NULL) = (execution_id IS NULL))
);

INSERT INTO gate_instances_new (rowid, ticket_id, stage_number, project_id, selection_json, flow_id, execution_id, work_completed, created_at, updated_at)
SELECT rowid, ticket_id, stage_number, project_id, selection_json, flow_id, execution_id, work_completed, created_at, updated_at
FROM gate_instances;

DROP TABLE gate_instances;
ALTER TABLE gate_instances_new RENAME TO gate_instances;
