SELECT id, manifest, execution_id FROM project_delegations
WHERE phase = 'running' AND execution_id IS NOT NULL
  AND json_extract(manifest, '$.executor') = json_extract(?1, '$')
ORDER BY id LIMIT 33;
