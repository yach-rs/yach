UPDATE workshop_links SET pending_revision = (SELECT current_revision FROM workshop_work_items WHERE id = work_item_id), updated_at = ?2
WHERE id = ?1 AND mode = 'linked' AND detached = 0 AND pending_revision IS NULL AND journal_step IS NULL
AND (SELECT current_revision FROM workshop_work_items WHERE id = work_item_id) > last_applied_revision;
