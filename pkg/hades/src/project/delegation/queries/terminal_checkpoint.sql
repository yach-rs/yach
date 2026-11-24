SELECT e.flow_id, c.commit_id, e.status_json, e.correlations_json
FROM workspace_finished_evidence e JOIN workspace_checkpoints c ON c.execution_id = e.execution_id
WHERE e.execution_id = ?1;
