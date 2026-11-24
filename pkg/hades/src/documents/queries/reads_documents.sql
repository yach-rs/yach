SELECT id, kind, title, current_version, excerpt, filer_agent_name, filer_provider,
       stage_number, updated_at, filing_location, size_estimate, latest_write_outcome,
       latest_write_error, latest_write_at, last_project_revision
FROM ticket_documents WHERE ticket_id = ?1 ORDER BY created_at, id
