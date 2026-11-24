UPDATE job_records SET landing_capture_json = NULL, landing_record_json = NULL
WHERE execution_id = ?1 AND landing_decision = 'discarded' AND landing_phase = 'done';
