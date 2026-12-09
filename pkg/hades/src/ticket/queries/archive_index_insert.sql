INSERT INTO ticket_archive_index (ticket_id, artifact_locator, artifact_digest, change_id)
SELECT ?1, ?2, ?3, ?4 WHERE EXISTS (
    SELECT 1 FROM ticket_archives WHERE ticket_id = ?1 AND finalized = 0
)
ON CONFLICT(ticket_id) DO NOTHING;
