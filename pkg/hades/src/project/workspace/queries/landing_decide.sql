UPDATE job_records
SET landing_decision = ?2,
    landing_phase = 'decided',
    discarded_at = ?3,
    discard_retention_deadline = ?4
WHERE execution_id = ?1 AND landing_decision IS NULL;
