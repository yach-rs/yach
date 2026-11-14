INSERT INTO project_local_bindings (project_id, root_path, known_base_commit)
VALUES (?1, NULL, ?2)
ON CONFLICT(project_id) DO UPDATE SET known_base_commit = excluded.known_base_commit;
