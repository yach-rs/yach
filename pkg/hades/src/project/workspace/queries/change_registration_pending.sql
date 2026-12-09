SELECT change_id, domain, descriptor, signed_bytes, event_id, state, ticket_id, kind, blob_hash, format_version, content_digest
FROM ticket_archive_changes WHERE state <> 'committed' ORDER BY change_id
