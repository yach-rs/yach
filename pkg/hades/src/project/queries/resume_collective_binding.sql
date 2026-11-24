UPDATE project_collective_bindings SET enabled_state = 'enabling'
WHERE project_id = ?1 AND collective_domain_id = ?2 AND enabled_state = 'disabled';
