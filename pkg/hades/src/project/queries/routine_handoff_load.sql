SELECT schedule, trigger_id, owner_machine, handoff_target, handoff_generation, handoff_attempts, handoff_payload_json, purpose, event_selector, source_binding, source_activation
FROM project_tasks WHERE project_id = ?1 AND flow_id = ?2;
