SELECT execution_id, kind, domain_id, signed_bytes, event_id, submission_state
FROM job_record_chain_effects
 WHERE submission_state IN ('pending_signing', 'awaiting_executor_signing', 'pending_submission', 'pending_commit');
