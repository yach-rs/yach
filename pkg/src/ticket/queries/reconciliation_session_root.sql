SELECT r.status, r.ticket_id, r.stage_number, r.execution_id, t.project_id, l.flow_id
FROM ticket_reconciliation_sessions r
LEFT JOIN tickets t ON t.id = r.ticket_id
LEFT JOIN ticket_stage_launches l ON l.ticket_id = r.ticket_id
    AND l.stage_number = r.stage_number AND l.execution_id = r.execution_id
WHERE r.session_id = ?1;
