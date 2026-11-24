SELECT COALESCE(MAX(revision), -1) + 1 FROM ticket_shape_history WHERE ticket_id = ?1
