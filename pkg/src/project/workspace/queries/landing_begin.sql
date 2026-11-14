INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landed_at, landing_phase)
VALUES (?1, ?2, '', 0, NULL, 'awaiting_decision')
ON CONFLICT(execution_id) DO NOTHING;
