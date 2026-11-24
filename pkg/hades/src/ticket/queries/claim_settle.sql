INSERT OR IGNORE INTO ticket_stage_settle (ticket_id, stage_number, flow_id, execution_id, decision_id, state)
SELECT ?1, ?2, ?3, ?4, ?5, 'pending'
WHERE EXISTS (SELECT 1 FROM tickets t JOIN ticket_stages s ON s.ticket_id = t.id
    WHERE t.id = ?1 AND t.current_stage = ?2 AND t.state = '"active"'
      AND s.stage_number = ?2 AND s.child_flow_id = ?3 AND s.execution_id = ?4 AND s.status = '"running"');
