SELECT t.state, t.current_stage, s.definition
FROM tickets t LEFT JOIN ticket_stages s
  ON s.ticket_id = t.id AND s.stage_number = t.current_stage
WHERE t.id = ?1;
