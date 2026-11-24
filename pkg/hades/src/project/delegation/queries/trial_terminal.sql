SELECT flow_id, status_json, correlations_json
FROM workspace_finished_evidence WHERE execution_id = ?1;
