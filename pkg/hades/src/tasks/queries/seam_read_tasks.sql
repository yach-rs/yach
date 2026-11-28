SELECT id, kind, title, payload, progress, created_at, updated_at, review_schema_snapshot, cancelled, superseded_by FROM todo_todos WHERE ticket_id = ?1 AND stage_number = ?2 ORDER BY rowid;
