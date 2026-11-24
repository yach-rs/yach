SELECT revision, slots, created_at FROM bundle_schema_revisions WHERE schema_id = ?1 ORDER BY revision;
