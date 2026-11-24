UPDATE project_delegations SET result_cleanup_done = 1
WHERE id = ?1 AND result_acknowledged = 1 AND result_commit = ?2 AND result_transfer_id = ?3;
