SELECT r.flow_id, r.execution_id, r.landing_marker, r.landing_decision,
       r.discard_retention_deadline, r.landed_at, r.captured_ticket_id, r.captured_stage_number
FROM job_records r
LEFT JOIN workspace_intents i ON i.flow_id = r.flow_id
WHERE r.captured_project_id = ?1 OR (r.captured_project_id IS NULL AND i.project_id = ?1)
ORDER BY r.landed_at DESC, r.execution_id DESC;
