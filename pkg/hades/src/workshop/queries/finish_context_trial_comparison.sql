UPDATE workshop_trials SET status = 'succeeded', updated_at = unixepoch()
WHERE id = ?1 AND status = 'running' AND flow_id IS NULL;
