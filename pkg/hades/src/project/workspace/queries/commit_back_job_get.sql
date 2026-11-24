SELECT flow_id, record_location, landing_marker
FROM job_records
WHERE execution_id = ?1;
