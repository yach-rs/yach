SELECT COALESCE(
    (SELECT provider FROM sonya_scope_sessions WHERE scope_kind = 'application'),
    (SELECT provider FROM project_sonya_sessions WHERE project_id = ?1 AND purpose = 'project' ORDER BY provider LIMIT 1)
) AS provider
WHERE provider IS NOT NULL;
