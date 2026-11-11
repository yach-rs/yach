SELECT id FROM tickets WHERE (?1 IS NULL OR project_id = ?1) ORDER BY rowid
