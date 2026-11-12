SELECT id, name, root_path, created_at, machine_kind
FROM projects WHERE root_path = ?1 AND machine_kind = 'yach_agent';
