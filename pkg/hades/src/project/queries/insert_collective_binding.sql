INSERT INTO project_collective_bindings
    (project_id, collective_domain_id, owner_user_id, genesis_fingerprint, enabled_state)
VALUES (?1, ?2, ?3, ?4, 'enabling')
ON CONFLICT(project_id) DO NOTHING;
