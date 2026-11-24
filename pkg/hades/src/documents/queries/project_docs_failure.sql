UPDATE ticket_documents SET latest_write_outcome = 'failed', latest_write_error = ?1, latest_write_at = ?2 WHERE id = ?3;
