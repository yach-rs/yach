SELECT captured_stage_number, flow_id, execution_id, landed_at
FROM job_records
WHERE captured_project_id = ?1 AND captured_ticket_id = ?2
  AND landing_marker = 1 AND landing_phase = 'done'
  AND landing_decision = 'accepted'
ORDER BY landed_at, execution_id;
