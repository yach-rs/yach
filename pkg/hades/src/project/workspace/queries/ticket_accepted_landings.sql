SELECT captured_stage_number, flow_id, execution_id
FROM job_records
WHERE captured_project_id = ?1 AND captured_ticket_id = ?2
  AND landing_marker = 1 AND landing_phase = 'done'
  AND landing_decision = 'accepted'
  AND (captured_stage_number > ?3
       OR (captured_stage_number = ?3 AND execution_id > ?4))
ORDER BY captured_stage_number, execution_id
LIMIT ?5;
