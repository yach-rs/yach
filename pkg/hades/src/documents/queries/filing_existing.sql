SELECT current_version, filing_location FROM ticket_documents WHERE id = ?1 AND ticket_id = ?2 AND kind = ?3;
