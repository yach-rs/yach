SELECT scope_kind, project_id, ticket_id, provider, session_id
FROM sonya_scope_sessions WHERE session_id = ?1;
