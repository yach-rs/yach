INSERT INTO project_slot_definitions (project_id, name, schema_json)
VALUES (?1, ?2, ?3)
ON CONFLICT(project_id, name) DO UPDATE SET schema_json = excluded.schema_json;
