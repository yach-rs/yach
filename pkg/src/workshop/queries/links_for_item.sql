SELECT id FROM workshop_links WHERE work_item_id = ?1 AND mode = 'linked' AND detached = 0 ORDER BY created_at, id;
