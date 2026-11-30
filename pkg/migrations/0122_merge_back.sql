CREATE TABLE ticket_takeoff_records (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    branch TEXT,
    commit_oid TEXT,
    overridden INTEGER NOT NULL DEFAULT 0 CHECK (overridden IN (0, 1)),
    PRIMARY KEY (ticket_id, stage_number)
);

CREATE TABLE ticket_approval_records (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    destination_override TEXT,
    edited_commit_message TEXT,
    PRIMARY KEY (ticket_id, stage_number)
);

CREATE TABLE ticket_commit_messages (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    execution_id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('preparing', 'ready', 'failed')),
    message TEXT,
    flow_id TEXT,
    prep_execution_id TEXT,
    fenced INTEGER NOT NULL DEFAULT 0 CHECK (fenced IN (0, 1)),
    PRIMARY KEY (ticket_id, stage_number, execution_id)
);

CREATE UNIQUE INDEX ticket_commit_messages_flow_id ON ticket_commit_messages (flow_id);

CREATE TABLE ticket_merge_back (
    ticket_id TEXT NOT NULL,
    stage_number INTEGER NOT NULL,
    attempt_id TEXT NOT NULL UNIQUE,
    flow_id TEXT,
    execution_id TEXT,
    worktree_id TEXT,
    worktree_path TEXT,
    managed_parent TEXT,
    destination TEXT,
    destination_tip TEXT,
    destination_pinned INTEGER NOT NULL DEFAULT 0 CHECK (destination_pinned IN (0, 1)),
    phase_ref_oid TEXT,
    state TEXT NOT NULL CHECK (state IN ('pending', 'running', 'failed-preserved', 'verified', 'returned')),
    terminal_evidence TEXT,
    refusal_reason TEXT,
    returned_commit TEXT,
    returned_attempt_id TEXT,
    session_resolved_attempt_id TEXT,
    session_resolved_commit TEXT,
    session_id TEXT,
    session_failed INTEGER NOT NULL DEFAULT 0 CHECK (session_failed IN (0, 1)),
    cleanup_status TEXT NOT NULL DEFAULT 'not-started' CHECK (cleanup_status IN ('not-started', 'done')),
    PRIMARY KEY (ticket_id, stage_number),
    UNIQUE (flow_id, execution_id)
);
