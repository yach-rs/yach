UPDATE remote_build_journal
SET resource_path = ?3, staged_length = ?4, staged_digest = ?5, updated_at = ?6, progress_at = ?6
WHERE run_id = ?1 AND role = ?2 AND (identity_frozen = 0 OR (?3 IS NULL AND ?4 = 0 AND ?5 IS NULL));
