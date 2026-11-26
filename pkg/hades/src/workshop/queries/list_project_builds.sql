SELECT w.id, r.payload_json, NULL
FROM workshop_work_items w
JOIN workshop_work_revisions r ON r.work_item_id = w.id AND r.revision = w.current_revision
WHERE w.room = 'build' AND w.state = 'active'
UNION ALL
SELECT w.id, r.payload_json, l.id
FROM workshop_work_items w
JOIN workshop_links l ON l.work_item_id = w.id AND l.project_id = ?1 AND l.detached = 0 AND l.mode = 'linked'
JOIN workshop_work_revisions r ON r.work_item_id = w.id AND r.revision = l.last_applied_revision
WHERE w.room = 'build' AND w.state = 'active';
