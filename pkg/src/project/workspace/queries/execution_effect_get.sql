SELECT domain_id, signed_bytes, event_id, submission_state
FROM job_record_chain_effects
WHERE execution_id = ?1 AND kind = ?2;
