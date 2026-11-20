UPDATE project_authority_submissions SET status = ?
WHERE kind = ? AND source_domain_id = ? AND source_user_id = ?
  AND source_proof_set_id = ? AND target_domain_id = ?
  AND signed_bytes IS NOT NULL AND event_id IS NOT NULL;
