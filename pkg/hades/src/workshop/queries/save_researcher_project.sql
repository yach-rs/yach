INSERT INTO workshop_researchers (room, project_id) VALUES (?1, ?2) ON CONFLICT(room) DO NOTHING;
