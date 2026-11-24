INSERT INTO project_local_bindings (project_id, root_path, agent_root)
SELECT id, ?2, CASE WHEN machine_kind = 'yach_agent' THEN 1 ELSE 0 END FROM projects WHERE id = ?1
ON CONFLICT(project_id) DO UPDATE SET root_path = excluded.root_path, agent_root = excluded.agent_root;
