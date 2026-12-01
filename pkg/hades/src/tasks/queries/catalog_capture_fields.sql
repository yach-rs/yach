SELECT c.schema_id, c.revision, c.field_name FROM todo_schema_capture_fields c
JOIN todo_schemas s ON s.id = c.schema_id AND s.current_revision = c.revision
ORDER BY c.schema_id;
