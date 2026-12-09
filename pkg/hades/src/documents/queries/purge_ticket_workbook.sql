DELETE FROM ticket_document_versions WHERE document_id IN (SELECT id FROM ticket_documents WHERE ticket_id = ?1)
  AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM ticket_documents WHERE ticket_id = ?1 AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
DELETE FROM ticket_gallery_images WHERE ticket_id = ?1 AND EXISTS (SELECT 1 FROM tickets WHERE id = ?1);
