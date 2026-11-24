INSERT INTO gate_roles (id, scope_kind, project_id, name, created_at)
VALUES (?1, ?2, ?3, ?4, ?5)
ON CONFLICT(id) DO UPDATE SET name = excluded.name;
