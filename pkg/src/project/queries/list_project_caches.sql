SELECT id, label, source, authorized_source, destination, mode
FROM project_caches WHERE project_id = ?1 ORDER BY id;
