UPDATE job_records
SET landing_phase = 'archived'
WHERE execution_id = ?1 AND landing_identity_json = ?2 AND landing_phase = 'decided';
