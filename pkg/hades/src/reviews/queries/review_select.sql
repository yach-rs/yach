SELECT ticket_id, request, result, requested_at, finalized_at, stage_number, schema_snapshot_json, task_schema_revision, child_of, deferred_at FROM reviews WHERE id = ?1;
