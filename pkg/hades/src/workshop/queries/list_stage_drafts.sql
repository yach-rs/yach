SELECT id, request, shapes_json, ready, work_item_id, attribution_json, created_at, updated_at FROM workshop_stage_drafts WHERE state = 'open' AND (?1 IS NULL OR id = ?1) ORDER BY updated_at DESC;
