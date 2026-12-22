UPDATE machine_removals SET state = 'removed'
WHERE machine_id = ?1 AND state = 'removing' AND local_applied = 1
  AND NOT EXISTS (
      SELECT 1 FROM removal_outbox o WHERE o.machine_id = ?1 AND o.delivered = 0
        AND NOT EXISTS (SELECT 1 FROM removed_machines r WHERE r.issuer = o.peer)
  );
