UPDATE job_records SET landing_record_json = ?2
WHERE execution_id = ?1 AND landing_record_json IS NULL;
