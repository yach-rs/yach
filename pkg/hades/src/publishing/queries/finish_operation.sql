UPDATE publishing_operations SET status = ?1, result = ?2, finished_at = unixepoch() WHERE id = ?3;
