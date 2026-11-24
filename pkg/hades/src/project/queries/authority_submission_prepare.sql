INSERT INTO project_authority_submissions (
    kind, source_domain_id, source_user_id, source_proof_set,
    source_proof_set_id, target_domain_id, signed_bytes, event_id, status
) VALUES (?, ?, ?, ?, ?, ?, NULL, NULL, 'signing')
ON CONFLICT (kind, source_domain_id, source_user_id, source_proof_set_id, target_domain_id) DO NOTHING;
