UPDATE workshop_work_items SET state = 'deleted' WHERE id = ?1 AND room = 'build' AND state != 'deleted';
