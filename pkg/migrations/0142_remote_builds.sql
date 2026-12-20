ALTER TABLE ticket_build_runs ADD COLUMN source_machine_id TEXT;
ALTER TABLE ticket_build_runs ADD COLUMN dispatch_role TEXT CHECK (dispatch_role IN ('owner', 'mirror'));
ALTER TABLE ticket_build_runs ADD COLUMN remote_phase TEXT CHECK (remote_phase IN ('staging', 'executing', 'uncertain'));
ALTER TABLE ticket_build_runs ADD COLUMN log_destination TEXT;
ALTER TABLE ticket_build_runs ADD COLUMN output_complete INTEGER;
ALTER TABLE ticket_build_runs ADD COLUMN omissions TEXT;
ALTER TABLE ticket_build_runs ADD COLUMN answers TEXT;
ALTER TABLE ticket_build_runs ADD COLUMN claim_machine_id TEXT;

UPDATE ticket_build_runs SET claim_machine_id = machine_id;

CREATE UNIQUE INDEX ticket_build_source_claim ON ticket_build_runs
    (claim_machine_id, workspace_identity, build_work_item_id)
    WHERE state = 'running' OR failure_category = 'outcome_unknown';

CREATE TABLE ticket_build_defaults (
    build_work_item_id TEXT NOT NULL,
    project_id TEXT,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('local', 'machine')),
    target_machine_id TEXT,
    CHECK ((target_kind = 'local' AND target_machine_id IS NULL)
        OR (target_kind = 'machine' AND target_machine_id IS NOT NULL))
) STRICT;

CREATE UNIQUE INDEX ticket_build_defaults_global ON ticket_build_defaults (build_work_item_id)
    WHERE project_id IS NULL;
CREATE UNIQUE INDEX ticket_build_defaults_project ON ticket_build_defaults (build_work_item_id, project_id)
    WHERE project_id IS NOT NULL;

CREATE TABLE ticket_build_allowed_machines (
    project_id TEXT NOT NULL,
    machine_id TEXT NOT NULL,
    PRIMARY KEY (project_id, machine_id)
) STRICT;

CREATE TABLE remote_build_journal (
    run_id TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('authority', 'owner', 'executor', 'mirror')),
    state TEXT NOT NULL,
    ticket_id TEXT,
    stage_number INTEGER,
    build_work_item_id TEXT NOT NULL,
    build_name TEXT NOT NULL,
    steps TEXT NOT NULL,
    answers TEXT NOT NULL,
    requester_kind TEXT NOT NULL,
    requester_session_id TEXT,
    source_machine TEXT NOT NULL,
    workspace_identity TEXT NOT NULL,
    target_machine TEXT NOT NULL,
    authority_machine TEXT NOT NULL,
    delegation_id TEXT,
    execution_id TEXT,
    admission_state TEXT CHECK (admission_state IN ('admitted', 'withdrawn')),
    handoff_state TEXT CHECK (handoff_state IN ('none', 'written', 'delivered')),
    staged_length INTEGER NOT NULL,
    staged_digest TEXT,
    resource_path TEXT,
    start_sent_at INTEGER,
    terminal_state TEXT,
    exit_code INTEGER,
    failure_category TEXT,
    final_stdout_length INTEGER,
    final_stderr_length INTEGER,
    identity_frozen INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    progress_at INTEGER NOT NULL,
    PRIMARY KEY (run_id, role),
    CHECK (role = 'authority' OR (admission_state IS NULL AND handoff_state IS NULL))
) STRICT;

-- Facts are appended by the journal owner and retained with frozen identities.
CREATE TABLE remote_build_ledger (
    run_id TEXT NOT NULL,
    role TEXT NOT NULL,
    seq INTEGER NOT NULL,
    fact TEXT NOT NULL,
    detail TEXT,
    at INTEGER NOT NULL,
    PRIMARY KEY (run_id, role, seq)
) STRICT;
