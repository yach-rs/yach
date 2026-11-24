INSERT INTO ticket_document_versions (document_id, version, content, title, filer_agent_name, filer_provider, filer_session_id, stage_number, created_at, size_estimate)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
ON CONFLICT(document_id, version) DO NOTHING;
