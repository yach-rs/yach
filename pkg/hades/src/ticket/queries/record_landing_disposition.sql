INSERT INTO ticket_landing_dispositions (execution_id, ticket_id, stage_number, flow_id, decision, basis, landing_effect)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, 'pending'
WHERE EXISTS (
    SELECT 1 FROM tickets AS t JOIN ticket_stages AS s ON s.ticket_id = t.id
    WHERE t.id = ?2 AND t.current_stage = ?3 AND t.state = ?7
      AND s.stage_number = ?3 AND s.child_flow_id = ?4 AND s.execution_id = ?1
)
ON CONFLICT(execution_id) DO NOTHING;
