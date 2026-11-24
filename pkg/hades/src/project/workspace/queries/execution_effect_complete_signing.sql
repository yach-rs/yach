UPDATE job_record_chain_effects
SET signed_bytes = ?3, event_id = ?4, submission_state = ?6
WHERE execution_id = ?1
  AND kind = ?2
  AND signed_bytes IS NULL
  AND event_id IS NULL
   AND submission_state IN (?5, 'awaiting_executor_signing');
