UPDATE workshop_trials SET status = ?2, flow_outcome = ?3, execution_id = ?4,
    observed_json = ?5, result_json = ?6, updated_at = unixepoch()
WHERE id = ?1 AND delegation_id = ?7;
