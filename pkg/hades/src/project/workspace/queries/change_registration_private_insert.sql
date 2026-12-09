INSERT INTO ticket_archive_changes
 (change_id, ticket_id, kind, content_digest, domain, descriptor, blob_hash, format_version)
SELECT ?1, ?2, 'private', ?3, ?4, NULL, ?5, ?6
WHERE EXISTS (SELECT 1 FROM ticket_archive_index WHERE ticket_id = ?2 AND change_id = ?1 AND artifact_digest = ?3)
ON CONFLICT DO NOTHING
