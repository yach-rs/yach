UPDATE publishing_profiles SET name = ?2, settings = ?3, updated_at = unixepoch()
WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM publishing_profiles WHERE name = ?2 AND id <> ?1)
