UPDATE project_tasks SET handoff_attempts = CASE WHEN handoff_attempts < 0 THEN handoff_attempts - 1 ELSE handoff_attempts + 1 END,
    handoff_next_at = ?5
WHERE project_id = ?1 AND flow_id = ?2 AND handoff_target = ?3 AND handoff_generation = ?4;
