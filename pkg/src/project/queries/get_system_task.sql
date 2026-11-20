SELECT flow_id, trigger_id, schedule, provision_state FROM project_tasks WHERE project_id = ?1 AND purpose = ?2;
