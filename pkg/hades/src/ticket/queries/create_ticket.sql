INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path, creation_key, work_instruction)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
WHERE NOT EXISTS (SELECT 1 FROM projects WHERE id = ?2 AND archived = 1)
ON CONFLICT (project_id, creation_key) DO NOTHING
