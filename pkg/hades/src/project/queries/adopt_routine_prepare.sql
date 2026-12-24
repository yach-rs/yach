UPDATE project_tasks SET owner_machine = ?3, adopt_state = 'prepared'
WHERE flow_id = ?1 AND project_id = ?2 AND fence_generation = ?4 AND adopt_state = 'adopting'
