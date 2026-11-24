SELECT landing_record_json, landing_decision FROM job_records
WHERE flow_id = ?1 AND execution_id = ?2 AND landing_marker = 1 AND landing_phase = 'done';
