PRAGMA defer_foreign_keys = ON;

CREATE TABLE workshop_work_revisions_backup AS SELECT * FROM workshop_work_revisions;
DROP TABLE workshop_work_revisions;

CREATE TABLE workshop_trials_new (
    id TEXT PRIMARY KEY,
    payload_json TEXT NOT NULL,
    payload_version INTEGER NOT NULL,
    source_json TEXT,
    baseline_json TEXT,
    flow_id TEXT,
    delegation_id TEXT,
    execution_id TEXT,
    status TEXT NOT NULL,
    flow_outcome TEXT,
    comparison_outcome TEXT,
    result_json TEXT,
    observed_json TEXT,
    projected_json TEXT,
    attribution_json TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
INSERT INTO workshop_trials_new
SELECT id, payload_json, payload_version, source_json, baseline_json, flow_id, delegation_id,
       execution_id, status, flow_outcome, comparison_outcome, result_json, observed_json,
       projected_json, attribution_json, created_at, updated_at FROM workshop_trials;
DROP TABLE workshop_trials;
ALTER TABLE workshop_trials_new RENAME TO workshop_trials;

CREATE TABLE workshop_work_revisions (
    id TEXT PRIMARY KEY,
    work_item_id TEXT NOT NULL REFERENCES workshop_work_items(id),
    revision INTEGER NOT NULL,
    payload_json TEXT NOT NULL,
    payload_version INTEGER NOT NULL,
    trial_id TEXT REFERENCES workshop_trials(id),
    created_at INTEGER NOT NULL,
    UNIQUE(work_item_id, revision)
);
INSERT INTO workshop_work_revisions
SELECT id, work_item_id, revision, payload_json, payload_version, trial_id, created_at
FROM workshop_work_revisions_backup;
DROP TABLE workshop_work_revisions_backup;

CREATE TABLE workshop_suggestions_new (
    id TEXT PRIMARY KEY,
    room TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('research', 'tweak')),
    objective TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    payload_json TEXT,
    attribution_json TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
INSERT INTO workshop_suggestions_new
SELECT id, room, CASE kind WHEN 'intent' THEN 'research' ELSE kind END, objective,
       evidence_json, payload_json, attribution_json, state, created_at FROM workshop_suggestions;
DROP TABLE workshop_suggestions;
ALTER TABLE workshop_suggestions_new RENAME TO workshop_suggestions;

CREATE TABLE workshop_project_patches_new (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    patch_json TEXT NOT NULL,
    room TEXT NOT NULL,
    rationale TEXT NOT NULL,
    attribution_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('proposed', 'applied', 'stale', 'failed', 'dismissed')),
    reason TEXT,
    created_at INTEGER NOT NULL
);
INSERT INTO workshop_project_patches_new
SELECT id, project_id, patch_json, room, rationale, attribution_json, status, reason, created_at
FROM workshop_project_patches;
DROP TABLE workshop_project_patches;
ALTER TABLE workshop_project_patches_new RENAME TO workshop_project_patches;
DROP TABLE workshop_intents;
