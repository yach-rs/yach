SELECT source_binding, owner_machine, fence_generation, handoff_target, trigger_id
FROM project_tasks WHERE flow_id = ?1
