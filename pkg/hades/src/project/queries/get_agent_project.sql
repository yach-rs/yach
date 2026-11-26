SELECT p.id, p.name, b.root_path, p.created_at, p.machine_kind, b.logo_png, p.build_log_dir
FROM projects p JOIN project_local_bindings b ON b.project_id = p.id
WHERE b.root_path = ?1 AND p.machine_kind = 'yach_agent';
