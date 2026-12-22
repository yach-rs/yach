SELECT o.peer FROM removal_outbox o
WHERE o.machine_id = ?1 AND o.delivered = 0
  AND NOT EXISTS (SELECT 1 FROM removed_machines r WHERE r.issuer = o.peer)
ORDER BY o.peer;
