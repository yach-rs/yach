UPDATE received_review_registrations SET outcome = NULL, outcome_reason = NULL, outcome_at = NULL
WHERE registration_id = ?1 AND state = 'pending-signing' AND outcome = 'signing-refused';
