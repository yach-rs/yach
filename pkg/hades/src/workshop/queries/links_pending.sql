SELECT id FROM workshop_links WHERE pending_revision IS NOT NULL AND detached = 0 ORDER BY created_at, id;
