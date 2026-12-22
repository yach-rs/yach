UPDATE received_review_registrations SET state = 'pending-submission', signed_record = ?2, pin = ?3,
    outcome = NULL, outcome_reason = NULL, outcome_at = NULL
WHERE registration_id = ?1 AND state = 'pending-signing' AND signed_record IS NULL;
