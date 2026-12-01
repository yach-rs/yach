UPDATE project_delegations
SET phase = CASE WHEN phase = 'running' THEN 'finished' ELSE phase END,
    result_commit = ?2, result_transfer_id = ?3, result_descriptor_json = ?4, result_ref = ?5,
    result_effect = COALESCE(result_effect, 'pending'),
    result_terminal_evidence_json = COALESCE(result_terminal_evidence_json, ?7),
    result_task_capture_json = ?8
WHERE id = ?1 AND phase IN ('running', 'finished', 'landed') AND execution_id = ?6
  AND (result_commit IS NULL OR result_commit = ?2)
  AND (result_transfer_id IS NULL OR result_transfer_id = ?3)
  AND (result_descriptor_json IS NULL OR result_descriptor_json = ?4)
  AND (result_ref IS NULL OR result_ref = ?5)
  AND (result_terminal_evidence_json IS NULL OR json(result_terminal_evidence_json) = json(?7))
  AND (result_descriptor_json IS NULL OR result_task_capture_json IS ?8);
