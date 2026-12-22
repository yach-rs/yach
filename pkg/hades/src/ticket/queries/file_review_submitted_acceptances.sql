SELECT a.path, a.source_path, a.accepted_commit, a.reviewer, a.accepted_at
FROM ticket_file_review_submitted_acceptances a JOIN ticket_file_reviews r ON r.id = a.review_id
WHERE a.review_id = ?1 AND r.ticket_id = ?2 ORDER BY a.path;
