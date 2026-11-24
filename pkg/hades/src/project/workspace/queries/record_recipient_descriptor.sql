SELECT publication_descriptor_json, landing_marker, landing_phase, discard_retention_deadline
FROM job_records WHERE execution_id = ?1;
