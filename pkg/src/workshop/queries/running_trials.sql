SELECT flow_id FROM workshop_trials
WHERE status IN ('running', 'uncertain') AND flow_id IS NOT NULL AND delegation_id IS NULL;
