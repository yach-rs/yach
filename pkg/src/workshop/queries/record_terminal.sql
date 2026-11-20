UPDATE workshop_trials
SET status = ?1, flow_outcome = ?2, execution_id = ?3, observed_json = ?4, updated_at = ?5
WHERE flow_id = ?6 AND status IN ('running', 'uncertain') AND delegation_id IS NULL;
