SELECT id, kind, title, current_version, excerpt, filer_agent_name, filer_provider,
       stage_number, updated_at, size_estimate
FROM ticket_documents WHERE ticket_id = ?1 ORDER BY created_at, id
