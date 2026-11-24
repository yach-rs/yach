INSERT INTO bundle_schema_projects (project_id, schema_id, attached_at) VALUES (?1, ?2, ?3) ON CONFLICT(project_id) DO UPDATE SET schema_id = excluded.schema_id, attached_at = excluded.attached_at;
