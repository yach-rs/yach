INSERT INTO project_permission_sets (project_id, id, name, created_at)
VALUES (?1, ?2, ?3, ?4)
ON CONFLICT(project_id, id) DO UPDATE SET name = excluded.name;
