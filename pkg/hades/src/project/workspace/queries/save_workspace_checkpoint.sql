INSERT INTO workspace_checkpoints (execution_id, change_id, commit_id) VALUES (?1, ?2, ?3)
ON CONFLICT(execution_id) DO UPDATE SET change_id = excluded.change_id, commit_id = excluded.commit_id;
