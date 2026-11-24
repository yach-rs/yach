SELECT u.target_json, u.owner_evidence_json, r.payload_json, u.launch_type
FROM workshop_launch_uses u
JOIN workshop_work_items i ON i.id = u.work_item_id AND i.room = 'terrain'
JOIN workshop_work_revisions r ON r.work_item_id = u.work_item_id AND r.revision = u.revision
WHERE u.project_id = ?1 AND u.launch_type = ?2;
