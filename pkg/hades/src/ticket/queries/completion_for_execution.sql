SELECT flow_id, status, completed_at
FROM flow_completions
WHERE execution_id = ?1;
