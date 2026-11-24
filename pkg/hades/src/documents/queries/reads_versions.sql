SELECT version, title, filer_agent_name, filer_provider, stage_number, created_at, size_estimate
FROM ticket_document_versions WHERE document_id = ?1 ORDER BY version
