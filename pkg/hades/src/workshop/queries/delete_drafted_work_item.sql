UPDATE workshop_work_items SET state = 'deleted' WHERE state = 'drafted' AND id = (SELECT work_item_id FROM workshop_stage_drafts WHERE id = ?1);
