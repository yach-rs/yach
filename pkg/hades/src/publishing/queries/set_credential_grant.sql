INSERT INTO publishing_credential_projects (credential_id, project_id, granted_at) VALUES (?1, ?2, unixepoch()) ON CONFLICT(credential_id, project_id) DO NOTHING
