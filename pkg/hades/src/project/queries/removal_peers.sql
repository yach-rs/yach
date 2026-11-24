SELECT peer FROM removal_outbox WHERE machine_id = ?1 AND delivered = 0 ORDER BY peer;
