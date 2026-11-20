UPDATE workshop_trials SET observed_json = ?2, updated_at = unixepoch()
WHERE id = ?1 AND status = 'running' AND flow_id IS NULL;
