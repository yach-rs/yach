UPDATE machine_removals SET unbinding_json = ?2, state = 'removing' WHERE machine_id = ?1 AND state = 'intent';
