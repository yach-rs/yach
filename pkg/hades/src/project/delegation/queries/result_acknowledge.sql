UPDATE project_delegations SET result_acknowledged = 1
WHERE id = ?1 AND (result_descriptor_json IS NOT NULL OR result_terminal_evidence_json IS NOT NULL)
  AND phase IN ('finished', 'landed');
