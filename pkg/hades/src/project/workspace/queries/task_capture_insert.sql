INSERT INTO task_captures
    (task_id, execution_id, ticket_id, stage_number, capture_index, capture_commit_id, created_at)
SELECT ?1, ?2, ?3, ?4,
       COALESCE((SELECT MAX(capture_index) + 1 FROM task_captures WHERE execution_id = ?2), 0),
       ?5, ?6
WHERE NOT EXISTS (SELECT 1 FROM task_capture_closes WHERE execution_id = ?2)
ON CONFLICT(task_id) DO NOTHING;
