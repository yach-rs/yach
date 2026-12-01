SELECT r.fields, r.schema, c.field_name FROM todo_schema_revisions r
LEFT JOIN todo_schema_capture_fields c ON c.schema_id = r.schema_id AND c.revision = r.revision
WHERE r.schema_id = ?1 AND r.revision = ?2;
