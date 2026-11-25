DELETE FROM workshop_project_patches
WHERE patch_json LIKE '{"contextSlot"%'
   OR patch_json LIKE '{"contextDocFix"%'
   OR patch_json LIKE '{"contextDocPromotion"%';
DROP TABLE project_gap_dismissals;
ALTER TABLE bundle_schemas ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
