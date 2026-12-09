SELECT change_id, domain, format_version
FROM ticket_archive_changes
WHERE ticket_id = ?1 AND kind = ?2 AND content_digest = ?3
