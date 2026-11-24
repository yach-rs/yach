SELECT version_id, schemas_json FROM project_schema_history
WHERE project_id = ?1 ORDER BY version_id DESC LIMIT 1;
