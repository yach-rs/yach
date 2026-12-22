SELECT n.id, n.path, n.source_path, n.anchor_kind, n.section, n.side, n.line,
       n.old_commit, n.new_commit, n.body, n.author, n.created_at
FROM ticket_file_review_submitted_notes n JOIN ticket_file_reviews r ON r.id = n.review_id
WHERE n.review_id = ?1 AND r.ticket_id = ?2 ORDER BY n.created_at, n.id;
