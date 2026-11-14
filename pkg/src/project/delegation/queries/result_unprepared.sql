SELECT id FROM project_delegations WHERE phase IN ('running', 'finished', 'landed') AND result_effect IS NULL ORDER BY id;
