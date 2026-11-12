SELECT id, name, root_path, created_at, machine_kind
FROM projects
WHERE id = ?1;
