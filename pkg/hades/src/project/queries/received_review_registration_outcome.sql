UPDATE received_review_registrations SET outcome = ?2, outcome_reason = ?3, outcome_at = ?4
WHERE registration_id = ?1 AND state != 'committed' AND outcome IS NOT 'rejected'
  AND (outcome IS NOT ?2 OR outcome_reason IS NOT ?3);
