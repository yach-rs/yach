UPDATE received_review_registrations SET state = 'pending-signing' WHERE registration_id = ?1 AND state = 'none';
