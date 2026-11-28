UPDATE todo_todos SET cancelled = 1, superseded_by = ?2 WHERE id = ?1;
