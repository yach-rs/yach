SELECT landing, gate_state FROM ticket_stage_sequence_state
WHERE ticket_id = ?1 AND stage_number = ?2 AND flow_id = ?3 AND execution_id = ?4;
