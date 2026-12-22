SELECT c.reason_key FROM ticket_file_review_submitted_reasons c
JOIN ticket_file_reviews r ON r.id = c.review_id
WHERE c.review_id = ?1 AND r.ticket_id = ?2 ORDER BY c.reason_key;
