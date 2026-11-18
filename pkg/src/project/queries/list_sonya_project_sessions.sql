SELECT s.session_id, p.id, p.name
FROM project_sonya_sessions s JOIN projects p ON p.id = s.project_id
WHERE s.purpose = 'project';
