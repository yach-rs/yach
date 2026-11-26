UPDATE todo_todos SET payload = coalesce(?1, payload), updated_at = ?2, title = coalesce(?4, title) WHERE id = ?3
AND (kind = 'affixed' OR EXISTS (SELECT 1 FROM ticket_stages s WHERE s.ticket_id = todo_todos.ticket_id
 AND s.stage_number = todo_todos.stage_number AND s.status = '"upcoming"' AND s.child_flow_id IS NULL AND s.execution_id IS NULL))
AND EXISTS (SELECT 1 FROM tickets t WHERE t.id = todo_todos.ticket_id AND t.state = '"active"'
 AND NOT EXISTS (SELECT 1 FROM ticket_archives a WHERE a.ticket_id = t.id));
