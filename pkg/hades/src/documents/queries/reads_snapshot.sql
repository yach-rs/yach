SELECT v.content FROM ticket_document_versions v JOIN ticket_documents d ON d.id = v.document_id
WHERE d.ticket_id = ?1 AND d.id = ?2 AND v.version = ?3
