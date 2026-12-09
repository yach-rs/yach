UPDATE ticket_archive_index SET
    source_unreadable = MAX(source_unreadable, ?2), destructive_failed = ?3,
    sessions_done = MAX(sessions_done, ?4), ticket_data_done = MAX(ticket_data_done, ?5),
    documents_done = MAX(documents_done, ?6), tasks_done = MAX(tasks_done, ?7),
    reviews_done = MAX(reviews_done, ?8), builds_done = MAX(builds_done, ?9),
    staging_done = MAX(staging_done, ?10)
WHERE ticket_id = ?1 AND EXISTS (
    SELECT 1 FROM ticket_archives WHERE ticket_id = ?1 AND finalized = 0
);
