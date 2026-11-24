UPDATE workshop_trials
SET status = 'running', updated_at = unixepoch()
WHERE id = ?1 AND status = 'pending' AND flow_id IS NULL;
