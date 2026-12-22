SELECT id, reviewer, submitted_at, verdict, summary, revision, changed_count, accepted_count, remaining_count
FROM ticket_file_reviews WHERE ticket_id = ?1 ORDER BY submitted_at DESC, id DESC;
