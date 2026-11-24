SELECT l.id, l.work_item_id, l.last_applied_revision, l.target_json
FROM workshop_links l JOIN workshop_work_items w ON w.id = l.work_item_id
WHERE l.project_id = ?1 AND l.detached = 0
  AND w.room = 'terrain' AND l.last_applied_revision IS NOT NULL;
