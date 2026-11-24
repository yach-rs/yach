UPDATE workshop_work_items SET state = 'drafted' WHERE id = ?1 AND room = 'stages' AND state IN ('active', 'archived');
