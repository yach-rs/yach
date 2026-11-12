CREATE TABLE workspace_intents (
    flow_id TEXT PRIMARY KEY NOT NULL,
    project_root TEXT,
    scope_json TEXT,
    recorded_root_ref TEXT,
    CHECK (
        (project_root IS NOT NULL AND recorded_root_ref IS NULL)
        OR (project_root IS NULL AND recorded_root_ref IS NOT NULL)
    )
);

CREATE TABLE job_records (
    execution_id TEXT PRIMARY KEY NOT NULL,
    flow_id TEXT NOT NULL,
    record_location TEXT NOT NULL,
    landing_marker INTEGER NOT NULL DEFAULT 0 CHECK (landing_marker IN (0, 1)),
    landed_at INTEGER
);

CREATE INDEX job_records_by_flow ON job_records (flow_id, execution_id);

