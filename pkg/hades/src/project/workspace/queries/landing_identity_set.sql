UPDATE job_records
SET landing_identity_json = ?2
WHERE execution_id = ?1 AND landing_identity_json IS NULL;
