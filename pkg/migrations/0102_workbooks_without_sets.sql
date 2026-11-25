DELETE FROM workshop_launch_uses
WHERE work_item_id IN (SELECT id FROM workshop_work_items WHERE room = 'context');
DELETE FROM workshop_links
WHERE work_item_id IN (SELECT id FROM workshop_work_items WHERE room = 'context');
DELETE FROM workshop_stage_drafts
WHERE work_item_id IN (SELECT id FROM workshop_work_items WHERE room = 'context')
   OR shapes_json LIKE '%"knowledgeIds"%'
   OR shapes_json LIKE '%"slots"%';
DELETE FROM workshop_work_revisions
WHERE work_item_id IN (SELECT id FROM workshop_work_items WHERE room = 'context');
DELETE FROM workshop_work_items WHERE room = 'context';
DELETE FROM workshop_launch_uses
WHERE adoption_id IN (SELECT id FROM workshop_trials WHERE json_extract(payload_json, '$.room') = 'context');
DELETE FROM workshop_trials WHERE json_extract(payload_json, '$.room') = 'context';
DELETE FROM workshop_suggestions WHERE json_extract(payload_json, '$.room') = 'context';
DELETE FROM workshop_bill_evidence WHERE room = 'context';
DROP TABLE bundle_schema_projects;
