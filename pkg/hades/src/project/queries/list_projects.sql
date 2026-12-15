SELECT p.id, p.name, b.root_path, p.created_at, p.machine_kind, b.project_id, b.logo_png, p.build_log_dir, p.archived
FROM projects p LEFT JOIN project_local_bindings b ON b.project_id = p.id
ORDER BY p.created_at, p.id;
