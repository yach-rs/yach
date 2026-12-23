SELECT execution_id, cleanup_id, record_json FROM workspace_cleanup AS cleanup
WHERE NOT EXISTS (
    SELECT 1 FROM workspace_roots WHERE execution_id = cleanup.execution_id
);
