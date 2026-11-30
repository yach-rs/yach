SELECT r.slots, r.has_gallery FROM bundle_schemas s JOIN bundle_schema_revisions r ON r.schema_id = s.id AND r.revision = s.current_revision
WHERE s.id = ?1;
