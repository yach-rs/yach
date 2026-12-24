SELECT trigger_id, owner_machine, handoff_target, adopt_state, purpose, source_binding, fence_generation
FROM project_tasks WHERE project_id = ?1 AND flow_id = ?2;
