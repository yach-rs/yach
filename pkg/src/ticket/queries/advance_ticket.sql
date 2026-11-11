UPDATE tickets SET current_stage = ?3, state = ?4
WHERE id = ?1 AND current_stage = ?2 AND state = '"active"';
