SELECT id FROM project_delegations WHERE result_effect = 'pending' OR (result_effect = 'done' AND result_acknowledged = 0) ORDER BY id;
