UPDATE tickets SET state = ?3 WHERE id = ?1 AND current_stage = ?2 AND state = '"active"';
