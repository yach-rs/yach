UPDATE project_sonya_sessions
SET session_id = ?2
WHERE session_id = ?1
  AND purpose IN (?3, ?4, ?5)
  AND project_id IN (SELECT id FROM projects WHERE machine_kind = 'yach_agent');
