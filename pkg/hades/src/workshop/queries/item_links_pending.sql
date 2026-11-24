SELECT count(*) FROM workshop_links WHERE work_item_id = ?1 AND detached = 0 AND pending_revision IS NOT NULL;
