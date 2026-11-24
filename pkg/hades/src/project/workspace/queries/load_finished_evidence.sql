SELECT status_json, correlations_json, flow_id
FROM workspace_finished_evidence
WHERE execution_id = ?1;
