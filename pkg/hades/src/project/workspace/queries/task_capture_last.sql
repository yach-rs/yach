SELECT capture_commit_id
FROM task_captures
WHERE execution_id = ?1
ORDER BY capture_index DESC
LIMIT 1;
