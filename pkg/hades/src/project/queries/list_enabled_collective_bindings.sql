SELECT project_id, collective_domain_id
FROM project_collective_bindings
WHERE enabled_state = 'enabled'
ORDER BY project_id;
