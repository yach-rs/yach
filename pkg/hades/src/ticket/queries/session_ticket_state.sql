SELECT t.state FROM ticket_interactive_sessions AS s JOIN tickets AS t ON t.id = s.ticket_id
WHERE s.session_id = ?1
UNION ALL
SELECT t.state FROM delegated_sessions AS d
JOIN ticket_stages AS s ON s.delegation_id = d.delegation_id
JOIN tickets AS t ON t.id = s.ticket_id
WHERE d.discuss_session_id = ?1
UNION ALL
SELECT t.state FROM ticket_merge_back AS m JOIN tickets AS t ON t.id = m.ticket_id
WHERE m.session_id = ?1 OR m.automated_session_id = ?1
UNION ALL
SELECT t.state FROM sonya_scope_sessions AS s JOIN tickets AS t ON t.id = s.ticket_id
WHERE s.scope_kind = 'ticket' AND s.session_id = ?1
LIMIT 1;
