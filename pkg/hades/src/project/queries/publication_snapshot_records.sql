SELECT flow_id, execution_id, captured_stage_number
FROM job_records
WHERE captured_project_id = ?1 AND captured_ticket_id = ?2
  AND captured_stage_number < ?3 AND landing_marker = 1 AND landing_phase = 'done'
ORDER BY captured_stage_number, flow_id, execution_id;
