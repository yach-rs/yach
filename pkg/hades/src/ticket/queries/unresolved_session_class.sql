SELECT 'sonya' FROM sonya_scope_sessions WHERE session_id = ?1 AND scope_kind IN ('project', 'application')
UNION ALL
SELECT 'ticket_sonya' FROM sonya_scope_sessions WHERE session_id = ?1 AND scope_kind = 'ticket'
UNION ALL
SELECT 'researcher' FROM project_sonya_sessions WHERE session_id = ?1 AND purpose LIKE 'researcher-%'
UNION ALL
SELECT 'reviewer' FROM gate_votes WHERE discuss_session_id = ?1 AND identity_kind = 'agent'
LIMIT 1;
