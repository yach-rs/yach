DELETE FROM todo_dependencies WHERE todo_id IN (SELECT id FROM todo_todos WHERE ticket_id = ?1)
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM todo_todos WHERE ticket_id = ?1 AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM todo_stage_plans WHERE ticket_id = ?1 AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
