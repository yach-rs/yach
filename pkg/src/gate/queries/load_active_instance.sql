SELECT i.project_id, i.selection_json, i.flow_id, i.execution_id, i.work_completed
FROM gate_instances i
JOIN tickets t ON t.id = i.ticket_id AND t.state = '"active"' AND t.current_stage = i.stage_number
JOIN ticket_stages s ON s.ticket_id = i.ticket_id AND s.stage_number = i.stage_number
    AND s.status = '"running"' AND s.execution_id IS i.execution_id AND s.child_flow_id IS i.flow_id
LEFT JOIN gate_openings o ON o.ticket_id = i.ticket_id AND o.stage_number = i.stage_number
WHERE i.ticket_id = ?1 AND i.stage_number = ?2 AND o.ticket_id IS NULL;
