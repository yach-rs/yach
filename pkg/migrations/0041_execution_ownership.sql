ALTER TABLE workspace_intents ADD COLUMN owner_kind TEXT;
ALTER TABLE workspace_intents ADD COLUMN owner_ref TEXT;
ALTER TABLE workspace_intents ADD COLUMN controller TEXT;
CREATE TABLE IF NOT EXISTS workspace_finished_evidence (
    execution_id TEXT PRIMARY KEY NOT NULL,
    flow_id TEXT NOT NULL,
    status_json TEXT NOT NULL,
    correlations_json TEXT NOT NULL
);
