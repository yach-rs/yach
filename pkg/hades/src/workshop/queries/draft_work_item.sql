UPDATE workshop_work_items SET state = 'drafted' WHERE id = ?1 AND room IN ('stages', 'context') AND state IN ('active', 'archived');
