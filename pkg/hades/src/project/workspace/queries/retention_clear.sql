UPDATE job_records
SET publication_descriptor_json = NULL, record_location = '',
    landing_result_json = ?3,
    landing_capture_json = NULL, landing_record_json = NULL,
    root_id = '', scope_json = '[]', root_mount = '', root_commit = ''
WHERE execution_id = ?1 AND landing_decision = 'discarded' AND landing_phase = 'done'
  AND landing_marker = 1 AND discard_retention_deadline IS NOT NULL AND discard_retention_deadline <= ?2
  AND publication_descriptor_json = ?4 AND landing_result_json = ?5;
