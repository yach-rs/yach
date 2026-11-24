UPDATE rotation_outbox SET delivered = 1 WHERE rotation_id = ?1 AND peer = ?2;
