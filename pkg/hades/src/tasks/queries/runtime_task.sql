SELECT id, kind, title, payload, CASE WHEN cancelled THEN 'cancelled' ELSE progress END, created_at, updated_at, ticket_id, superseded_by FROM todo_todos WHERE id = ?1;
