SELECT collective_domain_id, owner_user_id, genesis_fingerprint, enabled_state
FROM project_collective_bindings WHERE project_id = ?1;
