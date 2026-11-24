SELECT schedule, trigger_id, owner_machine, handoff_target, handoff_generation, handoff_attempts, handoff_payload_json, purpose
FROM project_tasks WHERE project_id = ?1 AND flow_id = ?2;
