SELECT s.ticket_id, s.stage_number, s.definition, s.status, 'stage'
FROM ticket_interactive_sessions i JOIN ticket_stages s
  ON s.ticket_id = i.ticket_id AND s.stage_number = i.stage_number
WHERE i.session_id = ?1
UNION ALL
SELECT s.ticket_id, s.stage_number, s.definition, s.status, 'stage'
FROM delegated_sessions d JOIN ticket_stages s ON s.delegation_id = d.delegation_id
WHERE d.discuss_session_id = ?1
UNION ALL
SELECT s.ticket_id, s.stage_number, s.definition, s.status, 'stage'
FROM ticket_merge_back m JOIN ticket_stages s
  ON s.ticket_id = m.ticket_id AND s.stage_number = m.stage_number
WHERE m.session_id = ?1 OR m.automated_session_id = ?1
UNION ALL
SELECT s.ticket_id, s.stage_number, s.definition, s.status, 'ticket_sonya'
FROM sonya_scope_sessions y JOIN tickets t ON t.id = y.ticket_id
JOIN ticket_stages s ON s.ticket_id = t.id AND s.stage_number = t.current_stage
WHERE y.scope_kind = 'ticket' AND y.session_id = ?1
LIMIT 1;
