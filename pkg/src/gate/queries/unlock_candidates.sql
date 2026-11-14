SELECT rowid, ticket_id, stage_number, kind
FROM gate_decisions
WHERE rowid > ?1 AND signer = 'user' AND kind IN ('approval', 'override')
ORDER BY rowid LIMIT 128
