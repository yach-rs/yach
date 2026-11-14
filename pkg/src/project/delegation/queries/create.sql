INSERT INTO project_delegations (id, manifest, phase)
SELECT ?1, ?2, 'prepared'
WHERE NOT EXISTS (SELECT 1 FROM removed_machines WHERE issuer IN (?3, ?4))
ON CONFLICT(id) DO NOTHING;
