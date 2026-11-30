SELECT id, name, revision, fields_json, task_schema_id, allow_parent, updated_at, NULL, finalization_message_json
FROM review_schemas WHERE id = ?1;
