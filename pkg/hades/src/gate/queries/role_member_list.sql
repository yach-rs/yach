SELECT agent_provider, agent_name FROM gate_role_assignments WHERE role_id = ?1 ORDER BY agent_provider, agent_name;
