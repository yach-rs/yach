UPDATE project_tasks SET source_activation = ?1,
  adopt_state = CASE WHEN ?11 = 1 AND adopt_state = 'prepared' THEN 'done' ELSE adopt_state END
WHERE project_id = ?2 AND flow_id = ?3 AND source_activation = ?4
  AND source_binding = ?5 AND owner_machine = ?6 AND fence_generation = ?7
  AND handoff_target IS ?8 AND adopt_state IS ?9 AND purpose IS NULL AND trigger_id = ?10;
