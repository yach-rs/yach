SELECT path, author, accepted_at FROM received_review_submitted_acceptances WHERE review_id = ?1 ORDER BY path, accepted_commit;
