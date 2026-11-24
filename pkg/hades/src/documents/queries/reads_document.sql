SELECT filing_location, vault_backend_id, last_project_revision, latest_write_outcome,
       latest_write_error, latest_write_at FROM ticket_documents WHERE ticket_id = ?1 AND id = ?2
