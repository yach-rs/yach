UPDATE workshop_trials SET flow_id = ?2, status = 'running', updated_at = unixepoch() WHERE id = ?1 AND status = 'pending';
