SELECT session_id FROM sonya_scope_sessions WHERE scope_kind = 'application'
UNION
SELECT s.session_id
FROM project_sonya_sessions AS s
JOIN projects AS p ON p.id = s.project_id
WHERE p.machine_kind = 'yach_agent' AND s.purpose IN (?1, ?2, ?3);
