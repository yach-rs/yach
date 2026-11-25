SELECT id, kind, title, payload, progress, created_at, updated_at FROM todo_todos WHERE ticket_id = ?1 AND stage_number = ?2 ORDER BY created_at, id;
