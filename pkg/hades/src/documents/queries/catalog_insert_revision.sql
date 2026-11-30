INSERT INTO bundle_schema_revisions (schema_id, revision, slots, created_at, has_gallery)
VALUES (?1, ?2, ?3, ?4, COALESCE(?5, (SELECT has_gallery FROM bundle_schema_revisions WHERE schema_id = ?1 AND revision = ?2 - 1), 0));
