INSERT INTO project_slot_values (project_id, name, value_json)
VALUES (?1, ?2, ?3)
ON CONFLICT (project_id, name) DO UPDATE SET value_json = excluded.value_json;
