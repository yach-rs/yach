SELECT review_id, state, outcome, outcome_reason, outcome_at, signed_record, pin, registration_body,
       collective_domain_id, owner, publisher, certificate_revision, reviewed_change_id, committed_height, artifact_digest,
       registration_id
FROM received_review_registrations WHERE review_id = ?1 AND outcome IS NOT 'rejected';
