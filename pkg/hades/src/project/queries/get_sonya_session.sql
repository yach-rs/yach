SELECT session_id, provider FROM project_sonya_sessions
WHERE project_id = ?1 AND purpose = ?2
ORDER BY rowid LIMIT 1;
