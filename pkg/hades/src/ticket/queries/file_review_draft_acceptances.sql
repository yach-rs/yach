SELECT path, source_path, accepted_commit, reviewer, accepted_at
FROM ticket_file_review_draft_acceptances WHERE ticket_id = ?1 ORDER BY path;
