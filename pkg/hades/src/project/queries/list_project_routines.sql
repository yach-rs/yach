SELECT flow_id, name, schedule, trigger_id, owner_machine, event_selector, source_binding, source_activation FROM project_tasks WHERE project_id = ?1 AND purpose IS NULL ORDER BY name, flow_id;
