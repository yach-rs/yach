SELECT s.id, s.name, s.current_revision, s.created_at, s.updated_at, COALESCE(r.has_gallery, 0)
FROM bundle_schemas s LEFT JOIN bundle_schema_revisions r ON r.schema_id = s.id AND r.revision = s.current_revision
ORDER BY s.name, s.id;
