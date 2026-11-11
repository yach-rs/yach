SELECT ticket_id, stage_number, flow_id, execution_id
FROM ticket_stage_sequence_state
WHERE effect_state = 'pending'
ORDER BY ticket_id, stage_number;
