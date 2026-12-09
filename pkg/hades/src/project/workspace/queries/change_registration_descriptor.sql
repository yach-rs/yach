UPDATE ticket_archive_changes SET descriptor = ?2
WHERE change_id = ?1 AND state = 'none' AND descriptor IS NULL
