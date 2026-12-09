SELECT ticket_id, kind, content_digest, domain, descriptor, blob_hash, format_version
FROM ticket_archive_changes WHERE change_id = ?1
