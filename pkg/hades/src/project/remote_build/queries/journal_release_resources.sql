UPDATE remote_build_journal
SET resource_path = NULL, staged_length = 0, staged_digest = NULL, updated_at = ?3
WHERE run_id = ?1 AND role = ?2 AND identity_frozen = 1;
