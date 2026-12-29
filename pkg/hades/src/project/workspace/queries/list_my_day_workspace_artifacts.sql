SELECT execution_id, root_id, NULL, record_json FROM workspace_roots WHERE json_extract(record_json, '$.flow_id') = ?1
UNION ALL
SELECT execution_id, NULL, cleanup_id, record_json FROM workspace_cleanup WHERE json_extract(record_json, '$.flow_id') = ?1;
