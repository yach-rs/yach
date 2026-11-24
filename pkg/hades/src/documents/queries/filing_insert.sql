INSERT INTO ticket_documents (id, ticket_id, kind, title, content_type, filing_location, filer_agent_name, filer_provider, filer_session_id, stage_number, created_at, updated_at, current_version, excerpt, size_estimate, latest_write_outcome)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, 1, ?12, ?13, 'none');
