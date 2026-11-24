UPDATE workshop_work_items SET state = ?3 WHERE id = ?1 AND room IN ('stages', 'context') AND state = ?2;
