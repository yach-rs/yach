SELECT task_id, ticket_id, stage_number, capture_index, capture_commit_id, created_at
FROM task_captures
WHERE execution_id = ?1
ORDER BY capture_index
LIMIT ?2;
