INSERT INTO projects (id, name, root_path, created_at, machine_kind)
VALUES (?1, ?2, ?3, ?4, 'yach_agent')
ON CONFLICT DO NOTHING;
