UPDATE ticket_archive_changes SET state = 'committed'
WHERE change_id = ?1 AND state = 'pending-commit'
