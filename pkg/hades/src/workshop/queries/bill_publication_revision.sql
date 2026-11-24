SELECT r.payload_json FROM workshop_work_revisions r
JOIN workshop_work_items i ON i.id = r.work_item_id
WHERE r.work_item_id = ?1 AND r.revision = ?2 AND i.room = 'publication';
