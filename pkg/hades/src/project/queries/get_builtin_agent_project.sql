SELECT b.root_path
FROM projects AS p
JOIN project_local_bindings AS b ON b.project_id = p.id
WHERE p.id = ?1 AND p.machine_kind = 'yach_agent';
