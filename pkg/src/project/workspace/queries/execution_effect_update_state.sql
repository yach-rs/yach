UPDATE job_record_chain_effects
SET submission_state = ?3
WHERE execution_id = ?1 AND kind = ?2;
