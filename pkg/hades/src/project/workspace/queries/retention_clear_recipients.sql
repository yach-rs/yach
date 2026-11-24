DELETE FROM job_record_recipients
WHERE execution_id = ?1 AND EXISTS (
    SELECT 1 FROM job_records WHERE execution_id = ?1
      AND landing_decision = 'discarded' AND landing_phase = 'done'
      AND landing_marker = 1 AND discard_retention_deadline IS NOT NULL
      AND discard_retention_deadline <= ?2 AND publication_descriptor_json = ?3
      AND landing_result_json = ?4
);
