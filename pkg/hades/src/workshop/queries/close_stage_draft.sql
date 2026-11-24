UPDATE workshop_stage_drafts SET state = ?2, updated_at = ?3 WHERE id = ?1 AND state = 'open';
