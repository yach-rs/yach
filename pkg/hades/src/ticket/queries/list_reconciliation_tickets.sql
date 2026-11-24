SELECT t.id FROM tickets AS t
WHERE NOT EXISTS (SELECT 1 FROM ticket_archives AS a WHERE a.ticket_id = t.id AND a.finalized = 1)
  AND (t.state = '"active"'
       OR json_type(t.state, '$.cancelling') = 'object'
       OR EXISTS (SELECT 1 FROM ticket_archives AS a WHERE a.ticket_id = t.id AND a.finalized = 0))
ORDER BY t.rowid;
