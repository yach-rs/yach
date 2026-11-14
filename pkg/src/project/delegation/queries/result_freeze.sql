UPDATE project_delegations SET result_commit = ?2, result_transfer_id = ?3
WHERE id = ?1 AND phase = 'running' AND execution_id = ?4
  AND result_commit IS NULL AND result_transfer_id IS NULL AND result_descriptor_json IS NULL;
