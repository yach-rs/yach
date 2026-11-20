CREATE TABLE workshop_researchers (
    room TEXT PRIMARY KEY,
    project_id TEXT NOT NULL
);

CREATE TABLE workshop_intents (
    id TEXT PRIMARY KEY,
    room TEXT NOT NULL,
    objective TEXT NOT NULL,
    state TEXT NOT NULL,
    readiness_json TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE workshop_suggestions (
    id TEXT PRIMARY KEY,
    room TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('intent', 'tweak')),
    objective TEXT NOT NULL,
    intent_id TEXT REFERENCES workshop_intents(id),
    evidence_json TEXT NOT NULL,
    payload_json TEXT,
    attribution_json TEXT NOT NULL,
    state TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE workshop_trials (
    id TEXT PRIMARY KEY,
    intent_id TEXT NOT NULL REFERENCES workshop_intents(id),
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

CREATE TABLE workshop_work_items (
    id TEXT PRIMARY KEY,
    room TEXT NOT NULL,
    current_revision INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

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

CREATE TABLE workshop_links (
    id TEXT PRIMARY KEY,
    work_item_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    mode TEXT NOT NULL,
    detached INTEGER NOT NULL DEFAULT 0,
    last_applied_revision INTEGER,
    applied_at INTEGER,
    pending_revision INTEGER,
    pending_reason TEXT,
    journal_step TEXT,
    journal_json TEXT,
    target_json TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX workshop_links_active ON workshop_links(work_item_id, project_id) WHERE detached = 0;

CREATE TABLE workshop_launch_uses (
    id TEXT PRIMARY KEY,
    adoption_id TEXT NOT NULL,
    work_item_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    project_id TEXT NOT NULL,
    target_json TEXT NOT NULL,
    launch_type TEXT NOT NULL,
    execution_id TEXT,
    session_id TEXT,
    owner_evidence_json TEXT NOT NULL,
    anchor_key TEXT,
    recorded_at INTEGER NOT NULL
);

CREATE UNIQUE INDEX workshop_launch_uses_anchor_key ON workshop_launch_uses(anchor_key);
CREATE INDEX workshop_launch_uses_execution_id ON workshop_launch_uses(execution_id);
CREATE INDEX workshop_launch_uses_session_id ON workshop_launch_uses(session_id);

-- --- bill evidence (subtask 14) ---
CREATE TABLE workshop_bill_evidence (
    id TEXT PRIMARY KEY,
    room TEXT NOT NULL,
    reason TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    attribution_json TEXT NOT NULL,
    verdict TEXT NOT NULL,
    failure TEXT,
    created_at INTEGER NOT NULL
);

-- project patch (subtask 13)
CREATE TABLE workshop_project_patches (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    patch_json TEXT NOT NULL,
    room TEXT NOT NULL,
    rationale TEXT NOT NULL,
    intent_id TEXT REFERENCES workshop_intents(id),
    attribution_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('proposed', 'applied', 'stale', 'failed', 'dismissed')),
    reason TEXT,
    created_at INTEGER NOT NULL
);
