SELECT id FROM project_delegations WHERE phase IN ('running', 'finished', 'landed') AND (result_effect IS NULL OR result_terminal_evidence_json IS NULL) ORDER BY id;
