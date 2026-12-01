SELECT execution_id, landed_commit_id, head_commit_id, base_commit_id
FROM task_capture_associations
WHERE ticket_id = ?1 AND stage_number = ?2;
