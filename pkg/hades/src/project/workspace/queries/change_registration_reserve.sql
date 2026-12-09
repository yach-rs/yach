INSERT INTO ticket_archive_changes
  (change_id, ticket_id, kind, content_digest, domain, format_version)
SELECT CASE WHEN ?3 = 'private' THEN
  (SELECT change_id FROM ticket_archive_index WHERE ticket_id = ?2 AND artifact_digest = ?4)
  ELSE ?1 END, ?2, ?3, ?4, ?5, ?6
WHERE ?3 <> 'private' OR EXISTS (
  SELECT 1 FROM ticket_archive_index WHERE ticket_id = ?2 AND artifact_digest = ?4
)
ON CONFLICT DO NOTHING
