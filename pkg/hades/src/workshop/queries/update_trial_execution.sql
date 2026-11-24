UPDATE workshop_trials SET execution_id = ?2, updated_at = unixepoch() WHERE id = ?1 AND flow_id = ?3 AND status = 'running';
