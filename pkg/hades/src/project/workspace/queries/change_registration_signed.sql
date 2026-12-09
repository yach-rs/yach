UPDATE ticket_archive_changes SET state = 'pending-submission', signed_bytes = ?2, event_id = ?3
WHERE change_id = ?1 AND state = 'pending-signing'
