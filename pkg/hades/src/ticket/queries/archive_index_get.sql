SELECT artifact_locator, artifact_digest, change_id, source_unreadable, destructive_failed,
       sessions_done, ticket_data_done, documents_done, tasks_done, reviews_done, builds_done, staging_done
FROM ticket_archive_index WHERE ticket_id = ?1;
