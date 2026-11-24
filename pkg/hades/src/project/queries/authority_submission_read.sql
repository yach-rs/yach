SELECT source_proof_set, signed_bytes, event_id, status
FROM project_authority_submissions
WHERE kind = ? AND source_domain_id = ? AND source_user_id = ?
  AND source_proof_set_id = ? AND target_domain_id = ?;
