SELECT trigger_id, owner_machine, handoff_target, adopt_state, purpose
FROM project_tasks WHERE project_id = ?1 AND flow_id = ?2;
