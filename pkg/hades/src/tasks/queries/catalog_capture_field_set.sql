INSERT INTO todo_schema_capture_fields (schema_id, revision, field_name) VALUES (?1, ?2, ?3)
ON CONFLICT (schema_id, revision) DO UPDATE SET field_name = excluded.field_name;
