SELECT flow_id, landing_phase, landing_decision, landing_marker, publication_descriptor_json,
       discard_retention_deadline, record_location, landing_result_json
FROM job_records WHERE execution_id = ?1;
