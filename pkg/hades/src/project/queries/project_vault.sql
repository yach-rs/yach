SELECT b.root_path, p.vault_root, p.machine_kind
FROM projects p LEFT JOIN project_local_bindings b ON b.project_id = p.id
WHERE p.id = ?1;
