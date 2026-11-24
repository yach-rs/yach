SELECT t.id, t.project_id, s.stage_number FROM ticket_stages s
JOIN tickets t ON t.id = s.ticket_id
WHERE s.child_flow_id = ?1 AND (s.execution_id IS NULL OR s.execution_id = ?2);
