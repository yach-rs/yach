SELECT id FROM gate_roles WHERE scope_kind = ?1 AND project_id IS ?2 AND id NOT LIKE 'human:%' ORDER BY name, id;
