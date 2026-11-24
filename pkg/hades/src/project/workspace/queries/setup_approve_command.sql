INSERT INTO workspace_setup_approvals (project_id, command, approved_at)
VALUES (?1, ?2, ?3)
ON CONFLICT (project_id, command) DO NOTHING;
