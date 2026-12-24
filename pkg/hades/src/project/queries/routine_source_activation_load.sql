SELECT source_binding, source_activation, trigger_id, owner_machine, fence_generation, handoff_target, adopt_state, purpose
FROM project_tasks WHERE project_id = ?1 AND flow_id = ?2;
