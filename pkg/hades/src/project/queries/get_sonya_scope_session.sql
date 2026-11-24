SELECT session_id, provider FROM sonya_scope_sessions
WHERE scope_kind = ?1 AND project_id IS ?2 AND ticket_id IS ?3;
