SELECT b.project_id
FROM project_local_bindings b JOIN projects p ON p.id = b.project_id
WHERE b.root_path IS NOT NULL AND p.machine_kind <> 'yach_agent';
