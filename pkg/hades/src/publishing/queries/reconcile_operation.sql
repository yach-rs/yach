UPDATE publishing_operations SET status = ?1, finished_at = unixepoch()
WHERE id = ?2 AND status IN ('running', 'uncertain');
