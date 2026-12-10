SELECT flow_id, name, schedule, trigger_id, owner_machine, event_selector FROM project_tasks WHERE project_id = ?1 AND (purpose IS NULL OR provision_state = 'provisioned') ORDER BY name, flow_id;
