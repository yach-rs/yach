UPDATE todo_todos SET progress = CASE WHEN ?1 = 'cancelled' THEN progress ELSE ?1 END,
    cancelled = (?1 = 'cancelled'), superseded_by = ?4, updated_at = ?2 WHERE id = ?3
AND EXISTS (SELECT 1 FROM tickets t WHERE t.id = todo_todos.ticket_id AND t.state = '"active"'
 AND NOT EXISTS (SELECT 1 FROM ticket_archives a WHERE a.ticket_id = t.id));
