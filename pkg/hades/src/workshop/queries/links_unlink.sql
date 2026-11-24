UPDATE workshop_links SET detached = 1, updated_at = ?2 WHERE id = ?1 AND detached = 0 AND pending_revision IS NULL;
