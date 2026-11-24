INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path, creation_key, publication_pin_json, work_instruction)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
ON CONFLICT (project_id, creation_key) DO NOTHING
