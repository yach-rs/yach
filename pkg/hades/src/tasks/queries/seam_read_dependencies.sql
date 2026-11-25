SELECT d.todo_id, d.depends_on FROM todo_dependencies d JOIN todo_todos t ON t.id = d.todo_id WHERE t.ticket_id = ?1 AND t.stage_number = ?2 ORDER BY d.todo_id, d.depends_on;
