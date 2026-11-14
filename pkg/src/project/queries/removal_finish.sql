UPDATE machine_removals SET state = 'removed' WHERE machine_id = ?1 AND state = 'removing' AND local_applied = 1 AND NOT EXISTS (SELECT 1 FROM removal_outbox WHERE machine_id = ?1 AND delivered = 0);
