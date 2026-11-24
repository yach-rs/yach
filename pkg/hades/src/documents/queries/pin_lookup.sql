SELECT a.schema_id, s.current_revision, r.slots
FROM bundle_schema_projects a
LEFT JOIN bundle_schemas s ON s.id = a.schema_id
LEFT JOIN bundle_schema_revisions r ON r.schema_id = s.id AND r.revision = s.current_revision
WHERE a.project_id = ?1
