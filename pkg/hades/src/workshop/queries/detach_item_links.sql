UPDATE workshop_links SET detached = 1, updated_at = ?2 WHERE work_item_id = ?1 AND detached = 0;
