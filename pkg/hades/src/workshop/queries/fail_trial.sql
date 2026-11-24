UPDATE workshop_trials SET status = ?2, result_json = ?3, updated_at = unixepoch() WHERE id = ?1 AND flow_id = ?4 AND status = 'running';
