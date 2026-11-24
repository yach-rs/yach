SELECT id, room, current_revision, created_at, state FROM workshop_work_items WHERE (?1 IS NULL OR room = ?2) AND state != 'deleted' ORDER BY created_at, id;
