SELECT t.owner_machine, t.trigger_id, p.archived
FROM project_tasks t JOIN projects p ON p.id = t.project_id
WHERE t.flow_id = ?1;
