UPDATE remote_build_journal SET admission_state = ?2, updated_at = ?3, progress_at = ?3
WHERE run_id = ?1 AND role = 'authority' AND (admission_state = ?2 OR (admission_state = 'admitted' AND ?2 = 'withdrawn'));
