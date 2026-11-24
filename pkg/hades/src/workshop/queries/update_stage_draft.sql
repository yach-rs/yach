UPDATE workshop_stage_drafts SET request = ?2, shapes_json = ?3, ready = ?4, work_item_id = ?5, attribution_json = ?6, updated_at = ?7 WHERE id = ?1 AND state = 'open';
