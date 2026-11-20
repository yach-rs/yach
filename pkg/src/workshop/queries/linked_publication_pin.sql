SELECT l.id, l.work_item_id, l.last_applied_revision, r.payload_json, l.target_json
FROM workshop_links l
JOIN workshop_work_items w ON w.id = l.work_item_id
JOIN workshop_work_revisions r ON r.work_item_id = l.work_item_id AND r.revision = l.last_applied_revision
WHERE l.project_id = ?1 AND l.mode = 'linked' AND l.detached = 0
  AND w.room = 'publication' AND l.applied_at IS NOT NULL
ORDER BY l.applied_at DESC, l.id DESC LIMIT 1;
