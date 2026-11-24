DELETE FROM todo_dependencies WHERE todo_id IN (SELECT id FROM todo_todos WHERE ticket_id = ?1 AND stage_number = ?2);
