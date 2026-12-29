UPDATE job_records SET captured_project_id = (SELECT project_id FROM workspace_intents WHERE flow_id = ?1)
WHERE flow_id = ?1 AND captured_project_id IS NULL AND EXISTS (SELECT 1 FROM workspace_intents WHERE flow_id = ?1);
