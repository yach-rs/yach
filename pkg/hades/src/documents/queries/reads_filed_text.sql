SELECT d.kind, d.title, v.content FROM ticket_documents d
JOIN ticket_document_versions v ON v.document_id = d.id AND v.version = d.current_version
JOIN ticket_bundle_pins p ON p.ticket_id = d.ticket_id
WHERE d.ticket_id = ?1 AND p.workbook_id = ?2
ORDER BY d.created_at, d.id;
