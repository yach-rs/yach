SELECT flow_id, execution_id, landing_marker, landing_decision, discard_retention_deadline,
       landed_at, captured_ticket_id, captured_stage_number, landing_record_json, publication_descriptor_json
FROM job_records
WHERE captured_project_id = ?1
ORDER BY execution_id
LIMIT 17 OFFSET ?2;
