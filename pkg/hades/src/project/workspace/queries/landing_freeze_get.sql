SELECT flow_id, landing_capture_json, landing_record_json, publication_descriptor_json
FROM job_records WHERE execution_id = ?1;
