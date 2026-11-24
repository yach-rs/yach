UPDATE project_tasks SET owner_machine = ?1
WHERE project_id = ?2 AND owner_machine IS NULL;
