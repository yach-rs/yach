INSERT INTO ticket_commit_messages (ticket_id, stage_number, execution_id, state, fenced, flow_id)
SELECT ?1, ?2, ?3, 'preparing', 0, ?4
WHERE EXISTS (
    SELECT 1 FROM tickets t JOIN ticket_stages s ON s.ticket_id = t.id
    WHERE t.id = ?1 AND t.state = '"active"' AND t.current_stage = ?2
      AND s.stage_number = ?2 AND s.execution_id = ?3
)
ON CONFLICT (ticket_id, stage_number, execution_id) DO UPDATE SET
    state = 'preparing', message = NULL, flow_id = excluded.flow_id, prep_execution_id = NULL
WHERE ticket_commit_messages.state = 'failed' AND ticket_commit_messages.fenced = 0
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1 AND state = '"active"' AND current_stage = ?2);
