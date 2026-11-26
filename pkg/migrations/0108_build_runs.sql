CREATE TABLE ticket_build_grants (
    project_id TEXT NOT NULL,
    set_work_item_id TEXT NOT NULL,
    phase_flow_id TEXT NOT NULL,
    build_work_item_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (project_id, set_work_item_id, phase_flow_id, build_work_item_id)
) STRICT;

CREATE TABLE ticket_build_runs (
    run_id TEXT PRIMARY KEY NOT NULL,
    ticket_id TEXT REFERENCES tickets(id) ON DELETE CASCADE,
    stage_number INTEGER,
    machine_id TEXT NOT NULL,
    workspace_identity TEXT NOT NULL,
    build_work_item_id TEXT NOT NULL,
    build_name TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'succeeded', 'failed')),
    exit_code INTEGER,
    failure_category TEXT,
    started_at INTEGER NOT NULL,
    finished_at INTEGER
) STRICT;

CREATE UNIQUE INDEX ticket_build_running_claim ON ticket_build_runs
    (machine_id, workspace_identity, build_work_item_id) WHERE state = 'running';
CREATE INDEX ticket_build_runs_ticket ON ticket_build_runs (ticket_id, started_at);

ALTER TABLE projects ADD COLUMN build_log_dir TEXT;
