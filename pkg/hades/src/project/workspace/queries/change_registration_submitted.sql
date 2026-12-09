UPDATE ticket_archive_changes SET state = 'pending-commit'
WHERE change_id = ?1 AND state = 'pending-submission'
