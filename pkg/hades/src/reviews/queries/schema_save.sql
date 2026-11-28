INSERT INTO review_schemas (id, name, revision, fields_json, task_schema_id, allow_parent)
VALUES (?1, ?2, ?3, ?4, ?5, ?6)
ON CONFLICT(id) DO UPDATE SET name = excluded.name, revision = excluded.revision,
    fields_json = excluded.fields_json, task_schema_id = excluded.task_schema_id, allow_parent = excluded.allow_parent;
