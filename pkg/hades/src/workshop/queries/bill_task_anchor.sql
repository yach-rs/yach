SELECT u.target_json, u.launch_type FROM workshop_launch_uses u JOIN workshop_work_revisions r
ON r.work_item_id = u.work_item_id AND r.revision = u.revision
JOIN workshop_work_items i ON i.id = r.work_item_id
WHERE u.project_id = ?1 AND u.launch_type = ?2 AND i.room = 'tasks';
