INSERT INTO received_review_submitted_acceptances (review_id, path, accepted_commit, author, accepted_at)
SELECT ?1, path, accepted_commit, author, accepted_at FROM received_review_draft_acceptances
WHERE collective_domain_id = ?2 AND change_id = ?3 AND accepted_commit = ?4;
