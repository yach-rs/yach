SELECT id, name, provider, settings FROM publishing_profiles
WHERE (?1 IS NULL OR EXISTS (SELECT 1 FROM publishing_profile_projects WHERE profile_id = id AND project_id = ?1))
ORDER BY name, id
