UPDATE ticket_archives SET finalized = 1 WHERE ticket_id = ?1 AND finalized = 0 AND sessions_stopped = 1
AND EXISTS (SELECT 1 FROM ticket_archive_index i WHERE i.ticket_id = ?1
  AND i.sessions_done = 1 AND i.ticket_data_done = 1 AND i.documents_done = 1
  AND i.tasks_done = 1 AND i.reviews_done = 1 AND i.builds_done = 1
  AND i.staging_done = 1 AND i.destructive_failed = 0);
