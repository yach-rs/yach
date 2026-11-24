UPDATE machine_removals SET local_applied = 1 WHERE machine_id = ?1 AND state = 'removing';
