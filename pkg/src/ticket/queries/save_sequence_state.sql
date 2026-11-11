INSERT INTO ticket_stage_sequence_state (ticket_id, stage_number, flow_id, execution_id, landing, gate_state, effect_state)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
WHERE EXISTS (
    SELECT 1 FROM ticket_stages AS s JOIN tickets AS t ON t.id = s.ticket_id
    WHERE s.ticket_id = ?1 AND s.stage_number = ?2 AND s.child_flow_id = ?3
      AND s.execution_id = ?4 AND s.status = ?8 AND t.current_stage = ?2 AND t.state = '"active"'
)
ON CONFLICT(ticket_id, stage_number) DO UPDATE SET
    landing = excluded.landing, gate_state = excluded.gate_state,
    effect_state = CASE WHEN effect_state IN ('done', 'pending', 'blocked', 'error') THEN effect_state ELSE excluded.effect_state END
WHERE flow_id = excluded.flow_id AND execution_id = excluded.execution_id;
