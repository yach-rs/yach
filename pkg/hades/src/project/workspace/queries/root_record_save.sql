INSERT INTO workspace_roots (
    root_id,
    execution_id,
    record_json,
    created_at
)
SELECT ?1, ?2, ?3, ?4
WHERE NOT EXISTS (
    SELECT 1 FROM project_tasks t JOIN projects p ON p.id = t.project_id
    WHERE t.flow_id = ?5 AND p.archived = 1
)
ON CONFLICT(root_id) DO UPDATE SET
    execution_id = excluded.execution_id,
    record_json = excluded.record_json,
    created_at = excluded.created_at;
