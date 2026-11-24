SELECT kind, source_domain_id, source_user_id, source_proof_set, source_proof_set_id,
       target_domain_id, signed_bytes, event_id
FROM project_authority_submissions
WHERE signed_bytes IS NOT NULL AND event_id IS NOT NULL
  AND status IN ('prepared', 'pending');
