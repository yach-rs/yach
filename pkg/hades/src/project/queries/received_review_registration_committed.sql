UPDATE received_review_registrations SET state = 'committed', outcome = NULL, outcome_reason = NULL, outcome_at = NULL
WHERE registration_id = ?1 AND state = 'pending-commit';
