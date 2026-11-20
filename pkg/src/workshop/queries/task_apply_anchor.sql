INSERT OR IGNORE INTO workshop_launch_uses (id, adoption_id, work_item_id, revision, project_id, target_json, launch_type, execution_id, owner_evidence_json, anchor_key, recorded_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?9, NULL, '{"kind":"ProjectTask"}', ?7, ?8);
