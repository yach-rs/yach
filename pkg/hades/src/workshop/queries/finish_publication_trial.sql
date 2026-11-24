UPDATE workshop_trials
SET status = ?2, result_json = ?3, observed_json = ?4, updated_at = unixepoch()
WHERE id = ?1 AND status = 'running' AND flow_id IS NULL;
