INSERT INTO removed_machines (machine_id, issuer) VALUES (?1, ?2)
ON CONFLICT(machine_id) DO UPDATE SET issuer = COALESCE(removed_machines.issuer, excluded.issuer)
WHERE removed_machines.issuer IS NULL OR excluded.issuer IS NULL OR removed_machines.issuer = excluded.issuer;
