UPDATE ticket_stage_sequence_state
SET effect_state = ?5, effect_outcome = ?6, landing = ?7
WHERE ticket_id = ?1 AND stage_number = ?2 AND flow_id = ?3 AND execution_id = ?4
  AND effect_state = 'pending';
