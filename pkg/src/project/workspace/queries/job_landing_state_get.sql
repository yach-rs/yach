SELECT flow_id, record_location, landing_marker, landing_phase, landing_result_json, landing_decision,
       discard_retention_deadline FROM job_records WHERE execution_id = ?1;
