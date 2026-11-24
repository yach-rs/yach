SELECT record_json
FROM workspace_roots
WHERE execution_id = ?1
ORDER BY created_at DESC
LIMIT 1;
