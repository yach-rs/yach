UPDATE project_delegations SET phase = 'running', execution_id = ?2
WHERE id = ?1 AND phase IN ('start_attempted', 'running')
  AND (execution_id IS NULL OR execution_id = ?2);
