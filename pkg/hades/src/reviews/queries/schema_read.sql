SELECT id, name, revision, fields_json, task_schema_id, allow_parent, updated_at, NULL FROM review_schemas WHERE id = ?1;
