SELECT set_id, referenced_set_id FROM capability_set_references WHERE project_id = ?1 ORDER BY set_id, referenced_set_id;
