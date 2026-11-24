SELECT d.id FROM project_delegations d
JOIN workspace_finished_evidence e ON d.execution_id = json_quote(e.execution_id)
WHERE d.phase = 'running';
