INSERT INTO job_record_chain_effects (execution_id, kind, domain_id, signed_bytes, event_id, submission_state)
VALUES (?1, ?2, ?3, ?4, ?5, ?6)
ON CONFLICT (execution_id, kind) DO NOTHING;
