UPDATE project_delegations
SET phase = CASE WHEN phase = 'running' THEN 'finished' ELSE phase END,
    result_commit = ?2, result_transfer_id = ?3, result_descriptor_json = ?4, result_ref = ?5, result_effect = 'pending'
WHERE id = ?1 AND phase IN ('running', 'finished', 'landed') AND execution_id = ?6 AND result_effect IS NULL
  AND (result_commit IS NULL OR result_commit = ?2)
  AND (result_transfer_id IS NULL OR result_transfer_id = ?3)
  AND (result_descriptor_json IS NULL OR result_descriptor_json = ?4)
  AND (result_ref IS NULL OR result_ref = ?5);
