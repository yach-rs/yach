INSERT OR IGNORE INTO sonya_scope_sessions
    (scope_kind, project_id, ticket_id, provider, session_id, created_at, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, unixepoch(), unixepoch());
