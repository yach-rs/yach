SELECT 1 FROM ticket_stages AS s JOIN ticket_archives AS a ON a.ticket_id = s.ticket_id
WHERE s.child_flow_id = ?1 AND a.finalized = 1 LIMIT 1;
