INSERT INTO review_schemas (id, name, revision, fields_json, task_schema_id, allow_parent, updated_at, finalization_message_json)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
ON CONFLICT(id) DO UPDATE SET name = excluded.name, revision = excluded.revision,
    fields_json = excluded.fields_json, task_schema_id = excluded.task_schema_id, allow_parent = excluded.allow_parent,
    updated_at = excluded.updated_at, finalization_message_json = excluded.finalization_message_json;
