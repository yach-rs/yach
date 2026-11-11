INSERT INTO workspace_roots (
    root_id,
    execution_id,
    record_json,
    created_at
)
VALUES (?1, ?2, ?3, ?4)
ON CONFLICT(root_id) DO UPDATE SET
    execution_id = excluded.execution_id,
    record_json = excluded.record_json,
    created_at = excluded.created_at;
