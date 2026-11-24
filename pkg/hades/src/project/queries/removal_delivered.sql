UPDATE removal_outbox SET delivered = 1 WHERE machine_id = ?1 AND peer = ?2;
