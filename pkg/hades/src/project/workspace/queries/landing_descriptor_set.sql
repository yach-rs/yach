UPDATE job_records SET publication_descriptor_json = ?2
WHERE execution_id = ?1 AND landing_marker = 1 AND publication_descriptor_json IS NULL;
