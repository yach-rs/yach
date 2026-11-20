UPDATE workshop_trials
SET status = 'failed', result_json = ?2, updated_at = unixepoch()
WHERE id = ?1 AND status = 'pending';
