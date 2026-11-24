SELECT t.project_id, d.vault_backend_id FROM ticket_documents d JOIN tickets t ON t.id = d.ticket_id WHERE d.id = ?1;
