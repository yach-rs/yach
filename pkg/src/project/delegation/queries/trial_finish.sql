UPDATE project_delegations
SET result_terminal_evidence_json = COALESCE(result_terminal_evidence_json, ?3), phase = 'finished'
WHERE id = ?1 AND phase = 'running' AND execution_id = ?2
  AND (result_terminal_evidence_json IS NULL OR json(result_terminal_evidence_json) = json(?3));
