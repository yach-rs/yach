SELECT flow_id, publication_descriptor_json, discard_retention_deadline, landing_marker
FROM job_records
WHERE execution_id = ?1;
