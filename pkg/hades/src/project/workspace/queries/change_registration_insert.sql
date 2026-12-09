INSERT INTO ticket_archive_changes
  (change_id, ticket_id, kind, content_digest, domain, descriptor, blob_hash, format_version)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
ON CONFLICT DO NOTHING
