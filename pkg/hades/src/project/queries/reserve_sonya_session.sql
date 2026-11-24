INSERT INTO project_sonya_sessions (project_id, provider, purpose, session_id)
VALUES (?1, ?2, ?3, ?4)
ON CONFLICT (project_id, provider, purpose) DO NOTHING;
