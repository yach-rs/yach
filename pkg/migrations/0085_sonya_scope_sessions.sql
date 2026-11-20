CREATE TABLE sonya_scope_sessions (
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('application', 'project', 'ticket')),
    project_id TEXT REFERENCES projects(id),
    ticket_id TEXT REFERENCES tickets(id),
    provider TEXT NOT NULL,
    session_id TEXT NOT NULL UNIQUE,
    instruction_state TEXT,
    instruction_claim_baseline INTEGER,
    instruction_claimed_text TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK (
        (scope_kind = 'application' AND project_id IS NULL AND ticket_id IS NULL)
        OR (scope_kind = 'project' AND project_id IS NOT NULL AND ticket_id IS NULL)
        OR (scope_kind = 'ticket' AND project_id IS NULL AND ticket_id IS NOT NULL)
    )
);

CREATE UNIQUE INDEX sonya_scope_sessions_project ON sonya_scope_sessions(project_id)
    WHERE scope_kind = 'project';
CREATE UNIQUE INDEX sonya_scope_sessions_ticket ON sonya_scope_sessions(ticket_id)
    WHERE scope_kind = 'ticket';
CREATE UNIQUE INDEX sonya_scope_sessions_application ON sonya_scope_sessions(scope_kind)
    WHERE scope_kind = 'application';

INSERT INTO sonya_scope_sessions (scope_kind, project_id, provider, session_id, created_at, updated_at)
SELECT 'project', p.id, s.provider, s.session_id, unixepoch(), unixepoch()
FROM projects p
JOIN project_sonya_sessions s ON s.project_id = p.id
WHERE p.machine_kind <> 'yach_agent' AND s.purpose = 'project'
    AND s.provider = (
        SELECT candidate.provider FROM project_sonya_sessions candidate
        WHERE candidate.project_id = p.id AND candidate.purpose = 'project'
        ORDER BY candidate.provider LIMIT 1
    );

INSERT INTO sonya_scope_sessions (scope_kind, provider, session_id, created_at, updated_at)
SELECT 'application', s.provider, s.session_id, unixepoch(), unixepoch()
FROM project_sonya_sessions s
JOIN projects p ON p.id = s.project_id
JOIN project_local_bindings b ON b.project_id = p.id
WHERE p.machine_kind = 'yach_agent' AND s.purpose = 'project'
    AND (b.root_path LIKE '%/agents/sonya' OR b.root_path LIKE '%\agents\sonya')
ORDER BY s.provider LIMIT 1;

UPDATE user_state
SET state = json_set(
    state,
    '$.first_touch.welcome_session_id',
    (SELECT session_id FROM sonya_scope_sessions WHERE scope_kind = 'application')
)
WHERE id = 1 AND json_extract(state, '$.first_touch.finished') = 1
    AND EXISTS (SELECT 1 FROM sonya_scope_sessions WHERE scope_kind = 'application');
