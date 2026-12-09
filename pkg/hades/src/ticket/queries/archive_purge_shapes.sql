SELECT h.shape_path FROM ticket_shape_history h
WHERE h.ticket_id = ?1
  AND NOT EXISTS (SELECT 1 FROM tickets t WHERE t.id <> ?1 AND t.shape_path = h.shape_path);
DELETE FROM ticket_shape_history WHERE ticket_id = ?1;
