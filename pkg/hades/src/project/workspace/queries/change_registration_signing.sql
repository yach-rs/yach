UPDATE ticket_archive_changes SET state = 'pending-signing'
WHERE change_id = ?1 AND state = 'none'
