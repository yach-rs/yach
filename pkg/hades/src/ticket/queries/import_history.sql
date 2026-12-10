INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path, work_instruction, closed_at, history_only, history_snapshot)
VALUES (?1, ?2, ?3, ?4, ?5, '', ?6, ?7, 1, ?8)
ON CONFLICT(id) DO NOTHING
