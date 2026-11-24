UPDATE project_delegations SET phase = ?3, execution_id = COALESCE(execution_id, ?4)
WHERE id = ?1 AND phase = ?2 AND (execution_id IS NULL OR ?4 IS NULL OR execution_id = ?4);
