SELECT provider FROM project_sonya_sessions
WHERE project_id = ?1 AND purpose = 'project' ORDER BY provider LIMIT 1;
