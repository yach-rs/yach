SELECT id, work_item_id, revision, payload_json, payload_version, trial_id, created_at FROM workshop_work_revisions WHERE work_item_id = ?1 ORDER BY revision;
