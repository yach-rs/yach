UPDATE tickets SET state = ?4, current_stage = ?5, shape_path = ?6
WHERE id = ?1 AND state = ?2 AND current_stage = ?3 AND shape_path = ?7
  AND NOT EXISTS (SELECT 1 FROM ticket_archives WHERE ticket_id = ?1)
