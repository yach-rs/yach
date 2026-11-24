UPDATE ticket_stages SET display_name = ?3
WHERE ticket_id = ?1 AND stage_number = ?2
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1 AND state = '"active"');
