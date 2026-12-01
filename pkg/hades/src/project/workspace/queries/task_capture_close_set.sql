INSERT INTO task_capture_closes (execution_id, head_commit_id, closed_at)
VALUES (?1, ?2, ?3)
ON CONFLICT(execution_id) DO NOTHING;
