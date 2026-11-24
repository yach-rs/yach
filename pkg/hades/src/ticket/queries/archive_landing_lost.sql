SELECT 1 FROM tickets t
JOIN ticket_stages s ON s.ticket_id = t.id AND s.stage_number = t.current_stage
WHERE t.id = ?1 AND t.state = '"active"' AND s.launch_failure = '"landingLost"';
