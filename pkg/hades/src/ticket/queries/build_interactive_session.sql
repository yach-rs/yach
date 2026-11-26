SELECT 1 FROM ticket_interactive_sessions i
JOIN ticket_stages s ON s.ticket_id = i.ticket_id AND s.stage_number = i.stage_number
WHERE i.session_id = ?1 AND s.ticket_id = ?2 AND s.stage_number = ?3
  AND i.execution_id = s.execution_id
UNION ALL
SELECT 1 FROM delegated_sessions d
JOIN ticket_stages s ON s.delegation_id = d.delegation_id
WHERE d.discuss_session_id = ?1 AND s.ticket_id = ?2 AND s.stage_number = ?3
  AND d.execution_id = s.execution_id
LIMIT 1;
