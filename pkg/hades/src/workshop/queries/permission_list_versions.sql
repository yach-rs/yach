SELECT revision, payload, created_at FROM workshop_permission_versions WHERE set_id = ?1 ORDER BY revision DESC;
