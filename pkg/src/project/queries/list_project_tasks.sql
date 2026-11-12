SELECT flow_id, name, schedule, trigger_id FROM project_tasks WHERE project_id = ?1 ORDER BY name, flow_id;
