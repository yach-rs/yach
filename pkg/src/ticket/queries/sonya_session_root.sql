SELECT b.root_path
FROM sonya_scope_sessions s
LEFT JOIN tickets t ON t.id = s.ticket_id AND s.scope_kind = 'ticket'
LEFT JOIN project_local_bindings b ON b.project_id = COALESCE(t.project_id, s.project_id)
WHERE s.session_id = ?1 AND s.scope_kind IN ('ticket', 'project');
