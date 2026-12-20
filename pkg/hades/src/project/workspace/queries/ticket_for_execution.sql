SELECT ticket_stages.ticket_id
FROM workspace_checkpoints
JOIN ticket_stages ON ticket_stages.execution_id = workspace_checkpoints.execution_id
WHERE workspace_checkpoints.execution_id = ?1;
