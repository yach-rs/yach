SELECT landing, gate_state, effect_state FROM ticket_stage_sequence_state
WHERE ticket_id = ?1 AND stage_number = ?2;
