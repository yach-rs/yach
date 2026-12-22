SELECT b.project_id, r.reviewed_change_id
FROM received_review_registrations r
JOIN project_collective_bindings b ON b.collective_domain_id = r.collective_domain_id
WHERE r.registration_id = ?1 AND b.enabled_state = 'enabled';
