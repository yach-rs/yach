INSERT INTO received_review_registrations (review_id, collective_domain_id, owner, publisher, certificate_revision, reviewed_change_id, committed_height, artifact_digest, registration_body, registration_id)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10
WHERE EXISTS (SELECT 1 FROM received_reviews WHERE id = ?1 AND collective_domain_id = ?2 AND change_id = ?6 AND committed_height = ?7 AND artifact_digest = ?8)
ON CONFLICT DO NOTHING;
