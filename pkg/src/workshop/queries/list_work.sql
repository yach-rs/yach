SELECT id, room, current_revision, created_at FROM workshop_work_items WHERE (?1 IS NULL OR room = ?2) ORDER BY created_at, id;
