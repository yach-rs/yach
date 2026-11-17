CREATE TABLE gate_roles (
    id TEXT PRIMARY KEY NOT NULL,
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('global', 'project')),
    project_id TEXT,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    CHECK ((scope_kind = 'global' AND project_id IS NULL) OR (scope_kind = 'project' AND project_id IS NOT NULL))
);

CREATE TABLE gate_role_assignments (
    role_id TEXT NOT NULL REFERENCES gate_roles(id) CHECK (role_id <> 'human:global' AND role_id NOT LIKE 'human:project:%'),
    agent_provider TEXT NOT NULL,
    agent_name TEXT NOT NULL,
    assigned_at INTEGER NOT NULL,
    UNIQUE (role_id, agent_provider, agent_name)
);

CREATE TABLE gate_quorum_policies (
    id TEXT PRIMARY KEY NOT NULL,
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('global', 'project')),
    project_id TEXT,
    mode TEXT NOT NULL CHECK (mode IN ('and', 'or')),
    revision INTEGER NOT NULL CHECK (revision > 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK ((scope_kind = 'global' AND project_id IS NULL) OR (scope_kind = 'project' AND project_id IS NOT NULL))
);

CREATE TABLE gate_quorum_policy_rules (
    policy_id TEXT NOT NULL REFERENCES gate_quorum_policies(id),
    position INTEGER NOT NULL CHECK (position >= 0),
    role_id TEXT NOT NULL REFERENCES gate_roles(id),
    required_approvals INTEGER NOT NULL CHECK (required_approvals > 0),
    PRIMARY KEY (policy_id, position)
);

CREATE TABLE gate_votes (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    vote_id TEXT NOT NULL UNIQUE,
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    execution_id TEXT NOT NULL,
    identity_kind TEXT NOT NULL CHECK (identity_kind IN ('user', 'agent')),
    agent_provider TEXT,
    agent_name TEXT,
    decision TEXT NOT NULL CHECK (decision IN ('yes', 'no')),
    reason TEXT,
    discuss_session_id TEXT,
    node_execution_id TEXT,
    request_correlation TEXT,
    source_decision_id TEXT UNIQUE,
    recorded_at INTEGER NOT NULL,
    CHECK ((identity_kind = 'user' AND agent_provider IS NULL AND agent_name IS NULL)
        OR (identity_kind = 'agent' AND agent_provider IS NOT NULL AND agent_name IS NOT NULL))
);

CREATE TABLE gate_openings (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    basis TEXT NOT NULL CHECK (basis IN ('quorum', 'override', 'user_open', 'historical')),
    opened_at INTEGER NOT NULL,
    evidence_json TEXT NOT NULL,
    PRIMARY KEY (ticket_id, stage_number)
);

CREATE TABLE gate_instances (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    project_id TEXT NOT NULL,
    selection_json TEXT NOT NULL,
    flow_id TEXT NOT NULL,
    execution_id TEXT NOT NULL,
    work_completed INTEGER NOT NULL CHECK (work_completed IN (0, 1)),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, stage_number)
);

CREATE TABLE ticket_review_attempts (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    execution_id TEXT NOT NULL,
    purpose TEXT NOT NULL CHECK (purpose IN ('agent_review', 'human_request')),
    member_key TEXT NOT NULL,
    attempt_number INTEGER NOT NULL CHECK (attempt_number > 0),
    status TEXT NOT NULL CHECK (status IN ('pending', 'launched', 'answered', 'expired', 'superseded', 'failed', 'launch_unknown', 'completed_without_vote', 'quiescing', 'closed')),
    managed_flow_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    flow_definition_json TEXT NOT NULL,
    request_correlation TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (ticket_id, stage_number, execution_id, purpose, member_key, attempt_number)
);

CREATE UNIQUE INDEX ticket_review_attempts_live
    ON ticket_review_attempts (ticket_id, stage_number, execution_id, purpose, member_key)
    WHERE status NOT IN ('superseded', 'failed', 'closed', 'answered', 'expired', 'completed_without_vote');

CREATE TABLE ticket_reconciliation_sessions (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    execution_id TEXT NOT NULL,
    session_id TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL CHECK (status IN ('reserved', 'launched', 'closed')),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (ticket_id, stage_number, execution_id)
);

ALTER TABLE project_delegations ADD COLUMN local_materialization_phase TEXT NOT NULL DEFAULT 'absent';
ALTER TABLE project_delegations ADD COLUMN local_ready_root_id TEXT;
ALTER TABLE project_delegations ADD COLUMN result_terminal_evidence_json TEXT;
ALTER TABLE workspace_intents ADD COLUMN review_parent_json TEXT;

UPDATE project_delegations
SET result_terminal_evidence_json = (
    SELECT json_object('flowId', e.flow_id, 'executionId', e.execution_id, 'status', json(e.status_json), 'correlations', json(e.correlations_json))
    FROM workspace_finished_evidence e
    WHERE project_delegations.execution_id = json_quote(e.execution_id)
)
WHERE result_terminal_evidence_json IS NULL;

INSERT OR IGNORE INTO gate_roles (id, scope_kind, project_id, name, created_at)
VALUES ('human:global', 'global', NULL, 'Human', 0);

INSERT OR IGNORE INTO gate_roles (id, scope_kind, project_id, name, created_at)
SELECT DISTINCT 'human:project:' || t.project_id, 'project', t.project_id, 'Human', 0
FROM ticket_stages s JOIN tickets t ON t.id = s.ticket_id
WHERE json_extract(s.definition, '$.stage.stage.gate') = 'flowCompletesWithApproval';

INSERT OR IGNORE INTO gate_quorum_policies (id, scope_kind, project_id, mode, revision, created_at, updated_at)
SELECT DISTINCT 'human-approval:project:' || t.project_id, 'project', t.project_id, 'and', 1, 0, 0
FROM ticket_stages s JOIN tickets t ON t.id = s.ticket_id
WHERE json_extract(s.definition, '$.stage.stage.gate') = 'flowCompletesWithApproval';

INSERT OR IGNORE INTO gate_quorum_policy_rules (policy_id, position, role_id, required_approvals)
SELECT id, 0, 'human:project:' || project_id, 1
FROM gate_quorum_policies WHERE id = 'human-approval:project:' || project_id;

UPDATE ticket_stages
SET definition = json_set(definition, '$.stage.stage.gate',
    json_object('quorum', json_object('policyId', 'human-approval:project:' ||
        (SELECT project_id FROM tickets WHERE id = ticket_stages.ticket_id))))
WHERE json_extract(definition, '$.stage.stage.gate') = 'flowCompletesWithApproval';

UPDATE ticket_stages
SET definition = json_set(definition, '$.stage.stage.gate', 'userOpen')
WHERE json_extract(definition, '$.stage.stage.gate') = 'flowCompletes';

INSERT OR IGNORE INTO gate_votes (vote_id, ticket_id, stage_number, execution_id, identity_kind, decision, source_decision_id, recorded_at)
SELECT id, ticket_id, stage_number, basis_execution_id, 'user', 'yes', id, recorded_at
FROM gate_decisions
WHERE kind = 'approval' AND signer = 'user' AND basis_ticket_id = ticket_id
    AND basis_stage_number = stage_number AND basis_execution_id IS NOT NULL
ORDER BY recorded_at, rowid;

INSERT OR IGNORE INTO gate_openings (ticket_id, stage_number, basis, opened_at, evidence_json)
SELECT ticket_id, stage_number, 'override', recorded_at,
    json_object('override', json_object('decisionId', id))
FROM gate_decisions WHERE kind = 'override'
ORDER BY recorded_at, rowid;

INSERT OR IGNORE INTO gate_openings (ticket_id, stage_number, basis, opened_at, evidence_json)
SELECT ticket_id, stage_number, 'historical', 0,
    json_object('historical', json_object('provenance', 'ticket_stage_sequence_state:' || flow_id || ':' || execution_id))
FROM ticket_stage_sequence_state WHERE gate_state = '"open"';
