INSERT INTO workspace_cleanup (execution_id, cleanup_id, record_json)
VALUES (?1, ?2, ?3)
ON CONFLICT(execution_id) DO NOTHING;
