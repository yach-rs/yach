DROP TABLE publishing_profile_projects;
DROP TABLE publishing_profiles;
DROP TABLE publishing_credential_projects;
ALTER TABLE tickets DROP COLUMN publication_pin_json;
ALTER TABLE publishing_operations DROP COLUMN workshop_pin_json;
ALTER TABLE publishing_operations DROP COLUMN workshop_pin_matched;
DELETE FROM workshop_launch_uses WHERE work_item_id IN (SELECT id FROM workshop_work_items WHERE room = 'publication');
DELETE FROM workshop_links WHERE work_item_id IN (SELECT id FROM workshop_work_items WHERE room = 'publication');
DELETE FROM workshop_stage_drafts WHERE work_item_id IN (SELECT id FROM workshop_work_items WHERE room = 'publication');
DELETE FROM workshop_work_revisions WHERE work_item_id IN (SELECT id FROM workshop_work_items WHERE room = 'publication');
DELETE FROM workshop_work_items WHERE room = 'publication';
DELETE FROM workshop_trials WHERE json_extract(payload_json, '$.room') = 'publication';
DELETE FROM workshop_suggestions WHERE room = 'publication';
DELETE FROM workshop_project_patches WHERE room = 'publication';
DELETE FROM workshop_bill_evidence WHERE room = 'publication';
UPDATE user_state
SET state = json_set(
    state,
    '$.bills',
    (SELECT json_group_array(json(value)) FROM json_each(user_state.state, '$.bills')
     WHERE json_extract(value, '$.number') != 'bill03Publication')
)
WHERE json_extract(state, '$.bills') IS NOT NULL;
