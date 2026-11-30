SELECT revision, slots, created_at, has_gallery FROM bundle_schema_revisions WHERE schema_id = ?1 ORDER BY revision;
