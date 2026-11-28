INSERT INTO reviews (id, ticket_id, request, result, requested_at, finalized_at, stage_number, schema_snapshot_json, task_schema_revision, child_of)
VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7, ?8, ?9);
