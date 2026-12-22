SELECT path, author, accepted_at, accepted_commit FROM received_review_draft_acceptances
WHERE collective_domain_id = ?1 AND change_id = ?2 AND accepted_commit = ?3 ORDER BY path, accepted_commit;
