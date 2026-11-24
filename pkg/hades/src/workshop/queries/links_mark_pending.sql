UPDATE workshop_links SET pending_revision = ?2, pending_reason = NULL, updated_at = ?3 WHERE work_item_id = ?1 AND mode = 'linked' AND detached = 0 AND journal_step IS NULL;
