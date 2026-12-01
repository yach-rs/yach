SELECT d.harness, COALESCE(MAX(v.revision), 0) FROM workshop_permission_definitions d LEFT JOIN workshop_permission_versions v ON v.set_id = d.id WHERE d.id = ?1 GROUP BY d.id, d.harness;
