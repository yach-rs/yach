UPDATE workshop_work_items SET state = 'active' WHERE id = ?1 AND state IN ('archived', 'drafted');
