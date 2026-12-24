SELECT 1 FROM project_tasks WHERE project_id = ?1 AND flow_id = ?2 AND owner_machine = ?3 AND fence_generation = ?4 AND handoff_target IS NULL;
