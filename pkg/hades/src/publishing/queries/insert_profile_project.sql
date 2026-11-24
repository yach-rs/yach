INSERT INTO publishing_profile_projects (profile_id, project_id) VALUES (?1, ?2) ON CONFLICT(profile_id, project_id) DO NOTHING
