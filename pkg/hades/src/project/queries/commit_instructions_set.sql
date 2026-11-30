UPDATE projects SET commit_instructions = NULLIF(?1, '') WHERE id = ?2;
