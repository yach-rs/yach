UPDATE project_authority_submissions
SET signed_bytes = ?, event_id = ?, status = 'prepared'
WHERE kind = ? AND source_domain_id = ? AND source_user_id = ?
  AND source_proof_set_id = ? AND target_domain_id = ?
  AND signed_bytes IS NULL AND event_id IS NULL;
