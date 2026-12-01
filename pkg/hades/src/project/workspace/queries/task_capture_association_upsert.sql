INSERT INTO task_capture_associations
    (ticket_id, stage_number, execution_id, landed_commit_id, head_commit_id, base_commit_id, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
ON CONFLICT(ticket_id, stage_number) DO UPDATE SET
    execution_id = excluded.execution_id,
    landed_commit_id = excluded.landed_commit_id,
    head_commit_id = excluded.head_commit_id,
    base_commit_id = excluded.base_commit_id,
    updated_at = excluded.updated_at;
