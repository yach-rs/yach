UPDATE project_tasks SET schedule = ?3, event_selector = ?4, source_binding = ?5, source_activation = ?6 WHERE project_id = ?1 AND flow_id = ?2;
