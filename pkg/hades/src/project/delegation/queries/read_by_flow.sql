SELECT id FROM project_delegations WHERE json_extract(manifest, '$.flow_id') = ?1;
