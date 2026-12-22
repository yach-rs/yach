INSERT INTO ticket_file_reviews
    (id, ticket_id, reviewer, submitted_at, verdict, summary, revision, changed_count, accepted_count,
     remaining_count)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10);
