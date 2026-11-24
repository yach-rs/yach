SELECT flow_id, landing_decision, landing_identity_json, landing_result_json, discard_retention_deadline, landing_phase, discarded_at FROM job_records WHERE execution_id = ?1;
