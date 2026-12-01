UPDATE project_delegations
SET result_commit = COALESCE(result_commit, ?2),
    result_transfer_id = COALESCE(result_transfer_id, ?3),
    result_terminal_evidence_json = COALESCE(result_terminal_evidence_json, ?5),
    result_task_capture_json = CASE WHEN result_commit IS NULL THEN ?6 ELSE result_task_capture_json END
WHERE id = ?1 AND phase = 'running' AND execution_id = ?4
  AND (result_commit IS NULL OR result_commit = ?2)
  AND (result_transfer_id IS NULL OR result_commit = ?2)
  AND (result_terminal_evidence_json IS NULL OR json(result_terminal_evidence_json) = json(?5))
  AND (result_commit IS NULL OR result_task_capture_json IS ?6);
