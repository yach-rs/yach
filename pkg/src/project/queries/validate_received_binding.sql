SELECT 1 FROM project_collective_bindings
WHERE collective_domain_id = ?1 AND enabled_state = 'enabled'
LIMIT 1;
